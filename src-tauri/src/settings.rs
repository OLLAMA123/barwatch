//! User settings: one small JSON file, sanitized on every load and save.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};

/// Modules that can appear in the menu bar, in the order the settings list them.
pub const MODULES: [&str; 14] =
    ["cpu", "mem", "gpu", "disk", "net", "batt", "ping", "temp", "wifi", "clock", "timer", "awake", "power", "fan"];
/// Widget styles a module can be drawn with. `auto` picks the module's default.
pub const STYLES: [&str; 6] = ["auto", "bars", "line", "gauge", "ring", "text"];
pub const CHEVRON_STYLES: [&str; 6] = ["chevron", "arrow", "dots", "eye", "line", "circle"];
/// Dashboard backdrop: opaque (small), classic blur or real Liquid Glass (macOS 26+); the two translucent ones need a transparent page, which costs GPU memory.
pub const MATERIALS: [&str; 1] = ["solid"];
/// What closing the lid does while the lid action is armed (Lidkill's modes). `nuke` halts
/// without flushing the disk cache: closest to pulling the power, and it can lose data.
pub const LID_ACTIONS: [&str; 5] = ["poweroff", "reboot", "hard", "hard-restart", "nuke"];
/// Power source the lid action is limited to.
pub const LID_WHEN: [&str; 3] = ["any", "battery", "ac"];
/// What happens when a timed keep-awake session runs out.
pub const END_ACTIONS: [&str; 3] = ["none", "display", "sleep"];

/// Keep-awake sessions: options, limits and triggers (a session runs while any trigger is true).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AwakeSettings {
    /// Also keep the display on; off lets the screen sleep while the Mac stays awake.
    pub display: bool,
    /// Notification when a session starts or ends.
    pub notify: bool,
    /// Begin an open-ended session when Barwatch starts.
    pub start_at_launch: bool,
    /// End the session on battery at or below this percent; 0 = never.
    pub low_battery: u32,
    /// Trigger: while on the power adapter.
    pub on_power: bool,
    /// Trigger: while any of these processes run (for example `Xcode`).
    pub apps: Vec<String>,
    /// Trigger: while connected to one of these Wi-Fi networks.
    pub wifi: Vec<String>,
    /// Trigger: while the battery is at or above this percent; 0 = off.
    pub battery_above: u32,
    /// Trigger: while the CPU is at or above this percent; 0 = off.
    pub cpu_above: u32,
    /// Keep running with the lid closed (`pmset disablesleep`), for sessions you start yourself.
    /// Asks for the administrator password once per session.
    pub lid: bool,
    /// Length of a session started from the menu toggle, `barwatch awake` or at launch, in
    /// minutes; 0 = until stopped.
    pub default_minutes: u32,
    /// One of `END_ACTIONS`: sleep the display or the Mac when a timed session runs out.
    pub end_action: String,
    /// Trigger: while the countdown timer runs.
    pub timer: bool,
    /// End the session when the CPU reaches this temperature in °C; 0 = never.
    pub max_temp_c: u32,
    /// Trigger: while the network moves at least this many KB/s (a download or upload), held
    /// for a minute after it drops; 0 = off.
    pub net_kbps: u32,
    /// Trigger: while an external display is connected.
    pub external_display: bool,
    /// Trigger: while an AI coding agent in `agent_names` is working (Claude Code, OpenCode,
    /// Kilo Code, Codex...). The session ends once every agent has been idle for `agent_idle_min`.
    pub agents: bool,
    /// Process names of the agents, matched exactly (case matters, so the Claude desktop app is
    /// not the `claude` command line).
    pub agent_names: Vec<String>,
    /// Minutes an agent must stay quiet before it counts as done (1-30).
    pub agent_idle_min: u32,
    /// One of `END_ACTIONS`: what happens when the last agent finishes and nothing else keeps
    /// the Mac awake.
    pub agent_end_action: String,
    /// Keep working with the lid closed while an agent works (uses the power helper).
    pub agent_lid: bool,
}

/// Agents recognised out of the box: the command each one runs as.
pub const AGENT_NAMES: [&str; 13] =
    ["claude", "claude-code", "opencode", "kilo", "kilocode", "codex", "gemini", "aider", "cursor-agent", "goose", "amp", "crush", "qwen"];

impl Default for AwakeSettings {
    fn default() -> Self {
        Self {
            display: true,
            notify: true,
            start_at_launch: false,
            low_battery: 0,
            on_power: false,
            apps: vec![],
            wifi: vec![],
            battery_above: 0,
            cpu_above: 0,
            lid: false,
            default_minutes: 0,
            end_action: "none".into(),
            timer: false,
            max_temp_c: 0,
            net_kbps: 0,
            external_display: false,
            agents: false,
            agent_names: AGENT_NAMES.iter().map(|s| s.to_string()).collect(),
            agent_idle_min: 2,
            agent_end_action: "none".into(),
            agent_lid: false,
        }
    }
}

impl AwakeSettings {
    pub fn sanitize(&mut self) {
        self.low_battery = self.low_battery.min(90);
        self.battery_above = self.battery_above.min(100);
        self.cpu_above = self.cpu_above.min(100);
        self.default_minutes = self.default_minutes.min(1440);
        if !END_ACTIONS.contains(&self.end_action.as_str()) {
            self.end_action = "none".into();
        }
        self.max_temp_c = if self.max_temp_c == 0 { 0 } else { self.max_temp_c.clamp(50, 110) };
        self.net_kbps = self.net_kbps.min(1_000_000);
        self.agent_idle_min = self.agent_idle_min.clamp(1, 30);
        if !END_ACTIONS.contains(&self.agent_end_action.as_str()) {
            self.agent_end_action = "none".into();
        }
        for list in [&mut self.apps, &mut self.wifi, &mut self.agent_names] {
            for s in list.iter_mut() {
                *s = s.trim().chars().take(60).collect();
            }
            list.retain(|s| !s.is_empty());
            dedupe(list);
            list.truncate(20);
        }
    }
}

/// Lid action (merged from Lidkill): what closing the lid does while armed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct LidSettings {
    /// One of `LID_ACTIONS`.
    pub action: String,
    /// Seconds the lid must stay shut before the action runs (0-60). Opening it cancels.
    pub delay_s: u32,
    /// One of `LID_WHEN`.
    pub when: String,
    /// Ignore lid closes while an external display is connected (clamshell use at a desk).
    pub ignore_external: bool,
    /// Notification when a countdown starts.
    pub notify: bool,
    /// Log what would happen instead of doing it.
    pub dry_run: bool,
    /// Arm when Barwatch starts.
    pub arm_at_launch: bool,
    /// Armed (until stopped) when Barwatch last ran: it arms again at launch, without a password
    /// once the power helper is installed. Kept by Barwatch, not edited by the settings page.
    pub armed: bool,
    /// Run `hook` right before the action. Off by default; the path alone does nothing.
    pub hook_enabled: bool,
    /// Absolute path of a script of yours, run as you (never as root).
    pub hook: String,
    /// Seconds the hook may run before it is stopped (1-30).
    pub hook_timeout_s: u32,
    /// Opening the lid cancels a countdown (else only the menu or the Lid Page do).
    pub cancel_on_open: bool,
    /// The countdown notification plays a sound.
    pub sound: bool,
    /// Lid Page (from Lidkill): on lid close, show this site with the countdown and a Cancel
    /// button (visible on an external display while the lid is shut).
    pub page_enabled: bool,
    pub page_url: String,
    /// Countdown while the Lid Page shows (5-120 s).
    pub page_secs: u32,
}

impl Default for LidSettings {
    fn default() -> Self {
        Self {
            action: "poweroff".into(),
            delay_s: 1,
            when: "any".into(),
            ignore_external: false,
            notify: false,
            dry_run: false,
            arm_at_launch: false,
            armed: false,
            hook_enabled: false,
            hook: String::new(),
            hook_timeout_s: 5,
            cancel_on_open: true,
            sound: false,
            page_enabled: false,
            page_url: String::new(),
            page_secs: 25,
        }
    }
}

impl LidSettings {
    pub fn sanitize(&mut self) {
        if !LID_ACTIONS.contains(&self.action.as_str()) {
            self.action = "poweroff".into();
        }
        self.delay_s = self.delay_s.min(60);
        if !LID_WHEN.contains(&self.when.as_str()) {
            self.when = "any".into();
        }
        self.hook = self.hook.trim().chars().take(1024).collect();
        self.hook_timeout_s = self.hook_timeout_s.clamp(1, 30);
        self.page_url = self.page_url.trim().chars().take(2048).collect();
        self.page_secs = self.page_secs.clamp(5, 120);
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct HideSettings {
    pub enabled: bool,
    /// Seconds before icons hide again after a reveal; 0 = never.
    pub auto_rehide_s: u32,
    /// Apps whose icons are always shown (Dimble's "Visible" section). Everything else is
    /// "Hidden" and comes back on a reveal.
    #[serde(alias = "keep_visible")]
    pub visible: Vec<String>,
    /// Apps that only come back on "reveal all" (Dimble's "Always Hidden" section).
    pub always_hidden: Vec<String>,
    /// Allowed system items while hidden, 0..=8 (macOS 27+).
    pub system_items: Vec<i32>,
    /// Reveal when the pointer rests in the menu bar's right part.
    pub hover: bool,
    pub hover_delay_ms: u32,
    /// Hide again as soon as you click somewhere else.
    pub click_away: bool,
    /// Middle click anywhere in the menu bar reveals or hides.
    pub middle_click: bool,
    /// A click on empty menu bar space reveals or hides.
    pub empty_click: bool,
    /// Show a chevron status item that reveals and hides.
    pub chevron: bool,
    pub chevron_style: String,
}

impl Default for HideSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_rehide_s: 10,
            visible: vec![],
            always_hidden: vec![],
            system_items: (0..=8).collect(),
            hover: false,
            hover_delay_ms: 300,
            click_away: true,
            middle_click: true,
            empty_click: false,
            chevron: true,
            chevron_style: "chevron".into(),
        }
    }
}

/// Opt-in notifications. Every rule has its own threshold; `0` switches a rule off.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AlertSettings {
    pub enabled: bool,
    pub cpu_pct: u32,
    pub cpu_secs: u32,
    pub mem_critical: bool,
    pub disk_free_pct: u32,
    pub battery_low: u32,
    pub battery_full: bool,
    pub temp_c: u32,
    pub ping_ms: u32,
    pub loss_pct: u32,
    pub outage: bool,
    pub captive: bool,
    pub cooldown_min: u32,
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            cpu_pct: 90,
            cpu_secs: 30,
            mem_critical: true,
            disk_free_pct: 10,
            battery_low: 20,
            battery_full: false,
            temp_c: 95,
            ping_ms: 0,
            loss_pct: 20,
            outage: true,
            captive: true,
            cooldown_min: 10,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub bar: Vec<String>,
    /// `items`: one status item per module (like Stats). `single`: one combined item.
    pub bar_mode: String,
    pub bar_labels: bool,
    /// Numbers only: no graph, capsule or ring next to any module.
    pub bar_text_only: bool,
    pub bar_interval_s: u32,
    /// Slower menu bar updates while on battery, in seconds; 0 = same as `bar_interval_s`.
    pub battery_interval_s: u32,
    /// Per-module widget style (see `STYLES`); missing = `auto`.
    pub widgets: BTreeMap<String, String>,
    pub ping_hosts: Vec<String>,
    pub ping_interval_s: u32,
    pub ping_warn_ms: u32,
    pub loss_window: u32,
    /// `passive`: loss from the regular probes. `active`: extra probe bursts (PingBar style).
    pub loss_mode: String,
    pub active_interval_s: u32,
    pub active_burst: u32,
    pub dns_probe: bool,
    pub captive_check: bool,
    /// Switch DNS back to the system default while a captive portal is active (asks for a
    /// password, like any DNS change).
    pub dns_auto_revert: bool,
    pub public_ip: bool,
    pub paused: bool,
    /// Show a Dock icon (off by default, like Stats).
    pub dock_icon: bool,
    /// One of `MATERIALS`; read when the dashboard opens.
    pub material: String,
    /// Seconds a closed dashboard stays ready (hidden) so opening it again is instant; then its
    /// process and memory are freed. 0 = free at once (lightest).
    pub ui_keep_s: u32,
    /// Install new releases automatically: checked every 6 hours, installed while Barwatch is
    /// idle (no keep-awake session, timer, lid countdown or open window), then restarted.
    pub update_check: bool,
    /// Count each app's network traffic per day (a cheap `nettop` reading every 5 s while traffic flows, else once a minute).
    pub net_apps: bool,
    pub awake: AwakeSettings,
    pub lid: LidSettings,
    /// Extra IANA time zones shown in the dashboard, e.g. `Europe/Berlin`.
    pub clocks: Vec<String>,
    pub alerts: AlertSettings,
    pub hide: HideSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bar: vec!["cpu".into(), "mem".into(), "ping".into()],
            bar_mode: "items".into(),
            bar_labels: true,
            bar_text_only: false,
            bar_interval_s: 2,
            battery_interval_s: 0,
            widgets: BTreeMap::new(),
            ping_hosts: vec!["1.1.1.1".into(), "8.8.8.8".into()],
            ping_interval_s: 2,
            ping_warn_ms: 200,
            loss_window: 50,
            loss_mode: "passive".into(),
            active_interval_s: 30,
            active_burst: 5,
            dns_probe: true,
            captive_check: true,
            dns_auto_revert: false,
            public_ip: false,
            paused: false,
            dock_icon: false,
            material: "solid".into(),
            ui_keep_s: 5,
            update_check: true,
            net_apps: true,
            awake: AwakeSettings::default(),
            lid: LidSettings::default(),
            clocks: vec![],
            alerts: AlertSettings::default(),
            hide: HideSettings::default(),
        }
    }
}

fn plain_host(raw: &str) -> Option<String> {
    let mut h = raw.trim();
    if let Some(i) = h.find("://") {
        h = &h[i + 3..];
    }
    h = h.split(['/', '?', '#']).next().unwrap_or("");
    if let Some(i) = h.rfind('@') {
        h = &h[i + 1..];
    }
    if h.matches(':').count() == 1 {
        h = h.split(':').next().unwrap_or("");
    }
    let h = h.trim_matches(['[', ']']);
    // No leading `-`: the host is an argument of `traceroute`, which would read it as an option.
    let ok = !h.is_empty()
        && h.len() <= 253
        && !h.starts_with('-')
        && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
    ok.then(|| h.to_ascii_lowercase())
}

/// Accepts `host`, `host:port`, `scheme://host/path`, IPv4 and bare IPv6; returns the bare host.
pub fn normalize_host(raw: &str) -> Option<String> {
    plain_host(raw)
}

/// `http(s)://host[:port]/path` with a lowercased scheme and host and a path free of anything a
/// URL may not hold. `None` for anything else.
fn normalize_url(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let scheme = ["https://", "http://"].into_iter().find(|s| lower.starts_with(s))?;
    let rest = raw[scheme.len()..].split('#').next().unwrap_or("");
    let (hostport, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, Some(p.parse::<u16>().ok().filter(|p| *p > 0)?)),
        _ => (hostport, None),
    };
    let host = plain_host(host).filter(|h| !h.contains(':'))?;
    let ok_path = path.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '<' | '>' | '`' | '{' | '}' | '|' | '^'));
    let url = format!("{scheme}{host}{}/{path}", port.map(|p| format!(":{p}")).unwrap_or_default());
    (ok_path && url.len() <= 300).then_some(url)
}

/// A ping target: a bare host (ICMP), `tcp:host:port` (time to open a TCP connection, for hosts
/// that drop ICMP) or an `http(s)://` URL (time to the first byte of a HEAD reply).
pub fn normalize_target(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return normalize_url(raw.trim());
    }
    let t = raw.trim().to_ascii_lowercase();
    let Some(rest) = t.strip_prefix("tcp:") else { return plain_host(&t) };
    let rest = rest.trim_start_matches('/');
    let (host, port) = rest.rsplit_once(':')?;
    let port: u16 = port.parse().ok().filter(|p| *p > 0)?;
    let host = plain_host(host).filter(|h| !h.contains(':'))?;
    Some(format!("tcp:{host}:{port}"))
}

/// A Lid Page address: plain http(s), a host, no spaces or quotes (it reaches a command line
/// and a page script).
pub fn valid_page_url(u: &str) -> bool {
    let rest = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty() && !r.starts_with('/'))
        && u.len() <= 2048
        && u.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '\\' | '<' | '>' | '`'))
}

/// A menu bar item id: a module, or one of Dimble's extras (`airdrop`, `lock`,
/// `sep:<n>`, `app:<bundle id>`, `sc:<Shortcut name>`).
pub fn valid_module(m: &str) -> bool {
    MODULES.contains(&m)
        || matches!(m, "airdrop" | "lock")
        || m.strip_prefix("sep:").is_some_and(|n| (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
        || m.strip_prefix("app:").is_some_and(valid_bundle_id)
        || m.strip_prefix("sc:").is_some_and(|n| (1..=64).contains(&n.chars().count()) && !n.chars().any(char::is_control))
}

fn valid_bundle_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn dedupe(v: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    v.retain(|x| seen.insert(x.clone()));
}

impl Settings {
    pub fn sanitize(&mut self) {
        self.bar.retain(|m| valid_module(m));
        dedupe(&mut self.bar);
        if self.bar_mode != "single" {
            self.bar_mode = "items".into();
        }
        self.awake.sanitize();
        self.lid.sanitize();
        if !MATERIALS.contains(&self.material.as_str()) {
            self.material = "solid".into();
        }
        self.widgets.retain(|m, s| MODULES.contains(&m.as_str()) && STYLES.contains(&s.as_str()) && s != "auto");
        self.bar_interval_s = self.bar_interval_s.clamp(1, 60);
        self.ui_keep_s = self.ui_keep_s.min(120);
        self.battery_interval_s = self.battery_interval_s.min(120);
        self.ping_interval_s = self.ping_interval_s.clamp(1, 60);
        self.ping_warn_ms = self.ping_warn_ms.clamp(10, 5000);
        self.loss_window = self.loss_window.clamp(10, 500);
        if self.loss_mode != "active" {
            self.loss_mode = "passive".into();
        }
        self.active_interval_s = self.active_interval_s.clamp(5, 600);
        self.active_burst = self.active_burst.clamp(2, 20);
        self.ping_hosts = self.ping_hosts.iter().filter_map(|h| normalize_target(h)).collect();
        dedupe(&mut self.ping_hosts);
        self.ping_hosts.truncate(4);
        if self.ping_hosts.is_empty() {
            self.ping_hosts = Settings::default().ping_hosts;
        }
        self.clocks.iter_mut().for_each(|z| *z = z.trim().to_string());
        self.clocks.retain(|z| {
            !z.is_empty() && z.len() <= 64 && z.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'))
        });
        dedupe(&mut self.clocks);
        self.clocks.truncate(6);

        let a = &mut self.alerts;
        a.cpu_pct = a.cpu_pct.min(100);
        a.cpu_secs = a.cpu_secs.clamp(5, 3600);
        a.disk_free_pct = a.disk_free_pct.min(90);
        a.battery_low = a.battery_low.min(90);
        a.temp_c = if a.temp_c == 0 { 0 } else { a.temp_c.clamp(40, 120) };
        a.ping_ms = a.ping_ms.min(5000);
        a.loss_pct = a.loss_pct.min(100);
        a.cooldown_min = a.cooldown_min.clamp(1, 1440);

        let h = &mut self.hide;
        h.auto_rehide_s = h.auto_rehide_s.min(3600);
        h.hover_delay_ms = h.hover_delay_ms.clamp(100, 2000);
        if !CHEVRON_STYLES.contains(&h.chevron_style.as_str()) {
            h.chevron_style = "chevron".into();
        }
        h.system_items.retain(|i| (0..=8).contains(i));
        h.system_items.sort_unstable();
        h.system_items.dedup();
        h.visible.retain(|b| valid_bundle_id(b));
        h.always_hidden.retain(|b| valid_bundle_id(b));
        dedupe(&mut h.visible);
        dedupe(&mut h.always_hidden);
        // One section per app: Visible wins over Always Hidden.
        let visible = h.visible.clone();
        h.always_hidden.retain(|b| !visible.contains(b));
        h.visible.truncate(200);
        h.always_hidden.truncate(200);
    }

    /// Missing or corrupt files fall back to defaults; a settings file must never block start-up.
    pub fn load(path: &Path) -> Self {
        let mut s: Settings = fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        s.sanitize();
        s
    }

    /// Atomic write (temp file + rename) so a crash cannot leave half a file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn awake_settings_are_cleaned() {
        let mut a = AwakeSettings {
            low_battery: 500,
            cpu_above: 250,
            apps: vec![" Xcode ".into(), "xcode ".into(), "".into(), "Xcode".into()],
            default_minutes: 99_999,
            end_action: "explode".into(),
            max_temp_c: 20,
            ..Default::default()
        };
        a.sanitize();
        assert_eq!((a.low_battery, a.cpu_above), (90, 100));
        assert_eq!((a.default_minutes, a.end_action.as_str(), a.max_temp_c), (1440, "none", 50));
        assert_eq!(a.apps, vec!["Xcode".to_string(), "xcode".to_string()]);
        let mut s = Settings { material: "glass".into(), ..Default::default() };
        assert!(valid_module("app:com.spotify.client") && valid_module("sc:Focus 25") && valid_module("sep:2") && valid_module("lock"));
        assert!(!valid_module("app:bad id;rm") && !valid_module("sep:x") && !valid_module("sc:") && !valid_module("nope"));
        assert!(
            valid_page_url("https://example.com/lid?x=1") && !valid_page_url("javascript:alert(1)") && !valid_page_url("https://a.com/'x")
        );
        assert!(!valid_page_url("https://") && !valid_page_url("file:///etc/passwd"));
        s.lid = LidSettings {
            action: "explode".into(),
            delay_s: 600,
            when: "solar".into(),
            hook_timeout_s: 0,
            page_secs: 1,
            ..Default::default()
        };
        assert!(!s.lid.hook_enabled, "hooks are off by default");
        s.sanitize();
        assert_eq!((s.lid.hook_timeout_s, s.lid.page_secs), (1, 5));
        assert_eq!(s.material, "solid");
        assert_eq!((s.lid.action.as_str(), s.lid.delay_s, s.lid.when.as_str()), ("poweroff", 60, "any"));
    }

    #[test]
    fn hosts_are_normalized() {
        assert_eq!(normalize_host("https://www.Google.com/search?q=1").as_deref(), Some("www.google.com"));
        assert_eq!(normalize_host("1.1.1.1:53").as_deref(), Some("1.1.1.1"));
        assert_eq!(normalize_host("2606:4700::1111").as_deref(), Some("2606:4700::1111"));
        assert_eq!(normalize_host("[2606:4700::1111]").as_deref(), Some("2606:4700::1111"));
        assert_eq!(normalize_host("bad host!"), None);
        assert_eq!(normalize_host("-w"), None, "would be a traceroute option");
        assert_eq!(normalize_target("tcp:-p:80"), None);
        assert_eq!(normalize_host("   "), None);
    }

    #[test]
    fn targets_may_be_tcp() {
        assert_eq!(normalize_target("TCP://Example.com:443").as_deref(), Some("tcp:example.com:443"));
        assert_eq!(normalize_target("tcp:1.2.3.4:22").as_deref(), Some("tcp:1.2.3.4:22"));
        assert_eq!(normalize_target("tcp:example.com"), None); // port required
        assert_eq!(normalize_target("tcp:example.com:0"), None);
        assert_eq!(normalize_target("tcp:bad host:80"), None);
        assert_eq!(normalize_target("8.8.8.8").as_deref(), Some("8.8.8.8"));
        assert_eq!(normalize_target("HTTPS://Example.COM/Status?x=1#top").as_deref(), Some("https://example.com/Status?x=1"));
        assert_eq!(normalize_target("http://example.com:8080").as_deref(), Some("http://example.com:8080/"));
        assert_eq!(normalize_target("https://example.com/a b"), None);
        assert_eq!(normalize_target("https://example.com:0/"), None);
        assert_eq!(normalize_target("https://bad host/"), None);
    }

    #[test]
    fn sanitize_clamps_and_repairs() {
        let mut s = Settings {
            bar: vec!["cpu".into(), "bogus".into(), "cpu".into()],
            bar_interval_s: 0,
            ping_interval_s: 9999,
            loss_window: 1,
            ping_hosts: vec!["!!".into()],
            ..Settings::default()
        };
        s.widgets.insert("cpu".into(), "line".into());
        s.widgets.insert("cpu2".into(), "line".into());
        s.widgets.insert("mem".into(), "nonsense".into());
        s.hide.system_items = vec![-1, 3, 3, 99];
        s.hide.visible = vec!["com.a.b".into(), "bad id".into()];
        s.hide.always_hidden = vec!["com.a.b".into(), "com.c.d".into()];
        s.alerts.cpu_pct = 500;
        s.sanitize();
        assert_eq!(s.bar, vec!["cpu"]);
        assert_eq!((s.bar_interval_s, s.ping_interval_s, s.loss_window), (1, 60, 10));
        assert_eq!(s.ping_hosts, Settings::default().ping_hosts);
        assert_eq!(s.widgets.len(), 1);
        assert_eq!(s.hide.system_items, vec![3]);
        assert_eq!(s.hide.visible, vec!["com.a.b"]);
        assert_eq!(s.hide.always_hidden, vec!["com.c.d"]); // visible wins
        assert_eq!(s.alerts.cpu_pct, 100);
    }

    #[test]
    fn partial_json_keeps_defaults() {
        let s: Settings = serde_json::from_str(r#"{"bar_labels":false,"unknown":1,"hide":{"keep_visible":["x.y"]}}"#).unwrap();
        assert!(!s.bar_labels);
        assert_eq!(s.ping_interval_s, 2);
        assert_eq!(s.hide.visible, vec!["x.y"]); // old field name still reads
    }
}
