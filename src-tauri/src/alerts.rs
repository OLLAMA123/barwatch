//! Opt-in notifications (Stats has thresholds, PingBar warns about outages). Rules are
//! evaluated by a pure function so they can be tested without a clock or a notification
//! center; delivery goes through `osascript`, which needs no bundle, entitlement or helper.

use crate::{history::Event, ping, settings::AlertSettings, stats::Snapshot};
use std::collections::HashMap;

#[derive(Debug, PartialEq, Clone)]
pub struct Alert {
    pub key: &'static str,
    pub title: String,
    pub body: String,
}

#[derive(Default)]
pub struct Engine {
    /// Last time (unix seconds) each rule fired, for the cooldown.
    fired: HashMap<&'static str, u64>,
    cpu_since: Option<u64>,
    captive_was_portal: bool,
    full_sent: bool,
}

impl Engine {
    fn cooled(&mut self, key: &'static str, now: u64, cooldown_s: u64) -> bool {
        match self.fired.get(key) {
            Some(t) if now.saturating_sub(*t) < cooldown_s => false,
            _ => {
                self.fired.insert(key, now);
                true
            }
        }
    }

    pub fn evaluate(&mut self, now: u64, cfg: &AlertSettings, s: &Snapshot, v: &ping::View, outage: Option<&Event>) -> Vec<Alert> {
        let mut out = vec![];
        if !cfg.enabled {
            self.cpu_since = None;
            return out;
        }
        let cd = cfg.cooldown_min as u64 * 60;
        let mut push = |e: &mut Engine, key: &'static str, title: &str, body: String| {
            if e.cooled(key, now, cd) {
                out.push(Alert { key, title: title.into(), body });
            }
        };

        // CPU: sustained, not a spike.
        if cfg.cpu_pct > 0 && s.cpu >= cfg.cpu_pct as f32 {
            let since = *self.cpu_since.get_or_insert(now);
            if now.saturating_sub(since) >= cfg.cpu_secs as u64 {
                push(
                    self,
                    "cpu",
                    "High CPU load",
                    format!("CPU has been above {}% for {} s ({:.0}% now).", cfg.cpu_pct, cfg.cpu_secs, s.cpu),
                );
            }
        } else {
            self.cpu_since = None;
        }
        if cfg.mem_critical && s.mem_pressure == 3 {
            push(self, "mem", "Memory pressure is critical", "macOS is compressing and swapping heavily. Close something.".into());
        }
        if cfg.disk_free_pct > 0 && s.disk_total > 0 {
            let free = 100.0 * (s.disk_total - s.disk_used.min(s.disk_total)) as f32 / s.disk_total as f32;
            if free <= cfg.disk_free_pct as f32 {
                push(self, "disk", "Disk almost full", format!("Only {free:.0}% of the startup disk is free."));
            }
        }
        if let Some(b) = &s.battery {
            let on_battery = !b.plugged && !b.charging;
            if cfg.battery_low > 0 && on_battery && b.percent <= cfg.battery_low as f32 {
                push(self, "batt_low", "Battery low", format!("{:.0}% left. Plug in soon.", b.percent));
            }
            if cfg.battery_full {
                if (b.full || b.percent >= 99.5) && b.plugged {
                    if !self.full_sent {
                        self.full_sent = true;
                        push(self, "batt_full", "Battery full", "You can unplug the charger.".into());
                    }
                } else if !b.plugged {
                    self.full_sent = false;
                }
            }
        }
        if cfg.temp_c > 0 {
            if let Some(t) = s.cpu_temp.filter(|t| *t >= cfg.temp_c as f32) {
                push(self, "temp", "Mac is running hot", format!("CPU temperature is {t:.0} °C."));
            }
        }
        if cfg.ping_ms > 0 {
            if let Some(t) = v.targets.iter().filter(|t| t.samples >= 5 && t.avg > 0.0).min_by(|a, b| a.avg.total_cmp(&b.avg)) {
                if t.avg >= cfg.ping_ms as f32 {
                    push(self, "ping", "Slow network", format!("Average latency to {} is {:.0} ms.", t.host, t.avg));
                }
            }
        }
        if cfg.loss_pct > 0 {
            if let Some(t) = v.targets.iter().find(|t| t.samples >= 20 && t.loss >= cfg.loss_pct as f32) {
                push(self, "loss", "Packet loss", format!("{:.0}% of probes to {} got no reply.", t.loss, t.host));
            }
        }
        if cfg.outage {
            match outage {
                Some(Event::Started) => {
                    // Each "down" gets its "back": a flapping network otherwise only heard "down".
                    self.fired.remove("outage_end");
                    push(self, "outage", "Network is down", "No host answers any more.".into())
                }
                Some(Event::Ended { secs }) => {
                    self.fired.remove("outage");
                    push(self, "outage_end", "Network is back", format!("The outage lasted {secs} s."));
                }
                None => {}
            }
        }
        if cfg.captive {
            let portal = v.captive.state == "portal";
            if portal && !self.captive_was_portal {
                push(self, "captive", "Captive portal", "This network wants you to sign in.".into());
            }
            self.captive_was_portal = portal;
        }
        out
    }
}

/// Shows a notification through the system. Fire and forget, never on the sampling path.
pub fn notify(title: &str, body: &str) {
    notify_sound(title, body, false);
}

/// `notify`, optionally with the system's alert sound.
pub fn notify_sound(title: &str, body: &str, sound: bool) {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut script = format!("display notification \"{}\" with title \"Top Frame\" subtitle \"{}\"", esc(body), esc(title));
    if sound {
        script += " sound name \"Sosumi\"";
    }
    let _ = std::process::Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|mut c| {
            std::thread::spawn(move || {
                let _ = c.wait();
            })
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iokit::Battery;

    fn on() -> AlertSettings {
        AlertSettings { enabled: true, ..Default::default() }
    }

    #[test]
    fn disabled_means_silent() {
        let mut e = Engine::default();
        let s = Snapshot { cpu: 100.0, mem_pressure: 3, ..Default::default() };
        assert!(e.evaluate(0, &AlertSettings::default(), &s, &ping::View::default(), None).is_empty());
    }

    #[test]
    fn cpu_needs_to_be_sustained_and_cools_down() {
        let (mut e, cfg) = (Engine::default(), on());
        let hot = Snapshot { cpu: 95.0, ..Default::default() };
        let v = ping::View::default();
        assert!(e.evaluate(100, &cfg, &hot, &v, None).is_empty()); // just started
        assert!(e.evaluate(120, &cfg, &hot, &v, None).is_empty()); // 20 s < 30 s
        assert_eq!(e.evaluate(131, &cfg, &hot, &v, None).len(), 1);
        assert!(e.evaluate(200, &cfg, &hot, &v, None).is_empty()); // cooldown (10 min)
        let calm = Snapshot { cpu: 10.0, ..Default::default() };
        assert!(e.evaluate(210, &cfg, &calm, &v, None).is_empty());
        assert!(e.evaluate(300, &cfg, &hot, &v, None).is_empty()); // timer restarted
    }

    #[test]
    fn battery_low_only_on_battery() {
        let (mut e, cfg) = (Engine::default(), on());
        let mk = |plugged| Snapshot { battery: Some(Battery { percent: 12.0, plugged, ..Default::default() }), ..Default::default() };
        assert!(e.evaluate(0, &cfg, &mk(true), &ping::View::default(), None).is_empty());
        let a = e.evaluate(1, &cfg, &mk(false), &ping::View::default(), None);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].key, "batt_low");
    }

    #[test]
    fn outage_events_and_captive_edge() {
        let (mut e, cfg) = (Engine::default(), on());
        let v = ping::View::default();
        let s = Snapshot::default();
        assert_eq!(e.evaluate(10, &cfg, &s, &v, Some(&Event::Started))[0].key, "outage");
        // the end notice must not be swallowed by the start's cooldown
        assert_eq!(e.evaluate(20, &cfg, &s, &v, Some(&Event::Ended { secs: 10 }))[0].key, "outage_end");
        // a second outage inside the cooldown still says both
        assert_eq!(e.evaluate(25, &cfg, &s, &v, Some(&Event::Started))[0].key, "outage");
        assert_eq!(e.evaluate(28, &cfg, &s, &v, Some(&Event::Ended { secs: 3 }))[0].key, "outage_end");
        let portal = ping::View { captive: ping::Captive { state: "portal".into(), url: None }, ..Default::default() };
        assert_eq!(e.evaluate(30, &cfg, &s, &portal, None)[0].key, "captive");
        assert!(e.evaluate(31, &cfg, &s, &portal, None).is_empty()); // edge-triggered
    }
}
