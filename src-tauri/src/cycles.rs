//! Battery cycle accounting: the exact cycle count, plus an estimate of the cycles avoided by
//! running from the power adapter instead of the battery.
//!
//! The battery controller counts the energy the Mac consumes while it is on AC
//! (`PowerTelemetryData.AccumulatedSystemEnergyConsumed`, microwatt-hours). That energy never
//! passes through the pack, so dividing it by the pack's design energy gives the equivalent
//! fraction of a cycle that was avoided.
//!
//! The totals live in one small JSON file next to the settings, so they survive restarts and
//! reboots. Gaps when the app was not running are never invented: only intervals that were
//! actually observed are counted, and a controller reset (reboot) only rebaselines the counters.

use crate::iokit::Battery;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Nominal pack voltage for the design-energy figure (4,629 mAh × 11.58 V ≈ 53.6 Wh).
pub const DESIGN_VOLTAGE_V: f64 = 11.58;
/// Apple's rated cycle life when the pack does not report its own design count.
pub const DESIGN_CYCLES_FALLBACK: u32 = 1000;
/// A gap longer than this is not attributed to either power source.
const MAX_GAP_S: u64 = 24 * 3600;
/// Battery readings arrive every few seconds while the dashboard is open; accumulate at most
/// this often. The controller updates its counters in batches of about a minute anyway.
const MIN_INTERVAL_S: u64 = 20;
/// Write the totals at most this often (plus immediately on a power-source or day change).
const SAVE_EVERY: Duration = Duration::from_secs(120);
/// Days of per-day history kept in the file (about 40 KB at the cap).
pub const KEEP_DAYS: usize = 400;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Day {
    pub energy_wh: f64,
    pub ac_s: f64,
    pub batt_s: f64,
    pub cycles: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct State {
    pub version: u32,
    pub first_seen: u64,
    pub last_seen: u64,
    /// Last raw controller counters, for interval deltas.
    pub last_acc_e: Option<u64>,
    pub last_acc_p: Option<u64>,
    pub last_acc_n: Option<u64>,
    pub last_on_ac: bool,
    pub energy_wh: f64,
    /// Wall time and energy-covered time on AC, seconds.
    pub ac_s: f64,
    pub energy_s: f64,
    pub batt_s: f64,
    pub samples: u64,
    pub reset_gaps: u32,
    pub design_mah: u32,
    pub design_cycles: u32,
    pub actual_cycles: u32,
    pub days: BTreeMap<String, Day>,
}

/// The numbers the dashboard shows. Cheap to clone; no history is included.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub actual_cycles: u32,
    pub design_cycles: u32,
    pub used_pct: f32,
    pub saved_cycles: f64,
    pub energy_wh: f64,
    pub ac_hours: f64,
    pub avg_ac_w: f64,
    pub per_30d: f64,
    pub today_saved: f64,
    pub tracked_days: f64,
    pub since: String,
    pub samples: u64,
    pub reset_gaps: u32,
}

pub struct Tracker {
    path: PathBuf,
    state: State,
    saved: Instant,
    dirty: bool,
    /// The first reading after a launch only rebaselines: time the app was not running is not
    /// attributed to either power source.
    fresh: bool,
}

impl Drop for Tracker {
    /// Flush the last few minutes of totals when the app quits normally.
    fn drop(&mut self) {
        let _ = self.save();
    }
}

impl Tracker {
    pub fn new(dir: &Path) -> Self {
        let path = dir.join("battery_cycles.json");
        let state = fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { path, state, saved: Instant::now(), dirty: false, fresh: true }
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Feeds one fresh battery reading. `now` is Unix seconds.
    pub fn observe(&mut self, b: &Battery, now: u64) {
        self.state.version = 1;
        if let Some(c) = b.cycles {
            self.state.actual_cycles = c;
        }
        if let Some(d) = b.design_mah.filter(|d| *d > 0) {
            self.state.design_mah = d;
        }
        if let Some(d) = b.design_cycles.filter(|d| *d > 0) {
            self.state.design_cycles = d;
        }
        if self.state.first_seen == 0 {
            self.state.first_seen = now;
        }
        let on_ac = b.plugged && b.amperage_ma.unwrap_or(0) > -100;
        let day = crate::history::local_date(now);

        if self.state.last_seen == 0 || self.fresh {
            self.fresh = false;
            self.baseline(b, now, day, on_ac);
            return;
        }

        let dt = now.saturating_sub(self.state.last_seen) as f64;
        if dt < MIN_INTERVAL_S as f64 {
            return;
        }

        let mut energy: Option<f64> = None;
        let mut covered = 0.0;
        let reset = counter_reset(self.state.last_acc_e, b.acc_energy)
            || counter_reset(self.state.last_acc_n, b.acc_count)
            || counter_reset(self.state.last_acc_p, b.acc_power);
        if reset {
            self.state.reset_gaps += 1;
        } else if dt <= MAX_GAP_S as f64 && on_ac {
            (energy, covered) = self.interval_energy(b, dt);
        }

        if dt <= MAX_GAP_S as f64 && !reset {
            let bucket = self.state.days.entry(day.clone()).or_default();
            if on_ac {
                self.state.ac_s += dt;
                bucket.ac_s += dt;
            } else {
                self.state.batt_s += dt;
                bucket.batt_s += dt;
            }
            if let Some(e) = energy.filter(|e| *e > 0.0 && plausible(*e, covered)) {
                self.state.energy_wh += e;
                self.state.energy_s += covered;
                bucket.energy_wh += e;
            }
            bucket.cycles = b.cycles.or(bucket.cycles);
        }

        let changed_source = self.state.last_on_ac != on_ac;
        let changed_day = day != crate::history::local_date(self.state.last_seen);
        self.state.last_seen = now;
        self.state.last_acc_e = b.acc_energy;
        self.state.last_acc_p = b.acc_power;
        self.state.last_acc_n = b.acc_count;
        self.state.last_on_ac = on_ac;
        self.state.samples += 1;
        self.dirty = true;
        if changed_source || changed_day {
            let _ = self.save();
        } else {
            self.maybe_save();
        }
    }

    fn baseline(&mut self, b: &Battery, now: u64, day: String, on_ac: bool) {
        self.state.last_seen = now;
        self.state.last_acc_e = b.acc_energy;
        self.state.last_acc_p = b.acc_power;
        self.state.last_acc_n = b.acc_count;
        self.state.last_on_ac = on_ac;
        self.state.samples += 1;
        self.state.days.entry(day).or_default().cycles = b.cycles;
        self.dirty = true;
        let _ = self.save();
    }

    /// Energy for the interval, using the controller's batch count to decide how much time the
    /// counter delta actually covers (the same rule as the standalone tracker).
    fn interval_energy(&self, b: &Battery, dt: f64) -> (Option<f64>, f64) {
        let (Some(ae), Some(be)) = (self.state.last_acc_e, b.acc_energy) else {
            return fallback(b, dt);
        };
        let de = be.saturating_sub(ae) as f64;
        let dn = match (self.state.last_acc_n, b.acc_count) {
            (Some(an), Some(bn)) => bn.saturating_sub(an) as f64,
            _ => 0.0,
        };
        let dp = match (self.state.last_acc_p, b.acc_power) {
            (Some(ap), Some(bp)) => bp.saturating_sub(ap) as f64,
            _ => 0.0,
        };
        if de <= 0.0 || dn <= 0.0 {
            return fallback(b, dt);
        }
        if dn > dt * 1.2 && dp > 0.0 {
            // The counter also covers older time: use the average power over its batch instead.
            (Some(dp / dn / 1000.0 * (dt / 3600.0)), dt)
        } else if dn < dt * 0.8 {
            // The Mac slept: count only the energy the controller actually accumulated.
            (Some(de / 1_000_000.0), dn.min(dt))
        } else {
            (Some(de / 1_000_000.0), dt)
        }
    }

    fn maybe_save(&mut self) {
        if self.dirty && self.saved.elapsed() >= SAVE_EVERY {
            let _ = self.save();
        }
    }

    pub fn save(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        self.trim();
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec(&self.state).map_err(io::Error::other)?)?;
        fs::rename(&tmp, &self.path)?;
        self.saved = Instant::now();
        self.dirty = false;
        Ok(())
    }

    fn trim(&mut self) {
        while self.state.days.len() > KEEP_DAYS {
            let first = self.state.days.keys().next().cloned();
            match first {
                Some(k) => {
                    self.state.days.remove(&k);
                }
                None => break,
            }
        }
    }

    pub fn report(&self, now: u64) -> Option<Report> {
        if self.state.samples == 0 {
            return None;
        }
        let design_mah = if self.state.design_mah > 0 { self.state.design_mah } else { 4629 };
        let design_wh = design_mah as f64 / 1000.0 * DESIGN_VOLTAGE_V;
        let design_cycles = if self.state.design_cycles > 0 { self.state.design_cycles } else { DESIGN_CYCLES_FALLBACK };
        let saved = if design_wh > 0.0 { self.state.energy_wh / design_wh } else { 0.0 };
        let energy_hours = self.state.energy_s / 3600.0;
        let avg_ac_w = if energy_hours > 0.0 { self.state.energy_wh / energy_hours } else { 0.0 };
        let today = self.state.days.get(&crate::history::local_date(now));
        let today_saved = today.map_or(0.0, |d| if design_wh > 0.0 { d.energy_wh / design_wh } else { 0.0 });
        Some(Report {
            actual_cycles: self.state.actual_cycles,
            design_cycles,
            used_pct: 100.0 * self.state.actual_cycles as f32 / design_cycles.max(1) as f32,
            saved_cycles: saved,
            energy_wh: self.state.energy_wh,
            ac_hours: self.state.ac_s / 3600.0,
            avg_ac_w,
            per_30d: avg_ac_w * 8.0 * 30.0 / design_wh.max(0.001),
            today_saved,
            tracked_days: now.saturating_sub(self.state.first_seen) as f64 / 86400.0,
            since: crate::history::local_date(self.state.first_seen),
            samples: self.state.samples,
            reset_gaps: self.state.reset_gaps,
        })
    }
}

fn counter_reset(prev: Option<u64>, now: Option<u64>) -> bool {
    matches!((prev, now), (Some(a), Some(b)) if b < a)
}

fn fallback(b: &Battery, dt: f64) -> (Option<f64>, f64) {
    // Only trust an instantaneous reading across a short gap.
    if dt <= 900.0 {
        if let Some(mw) = b.sys_mw {
            return (Some(mw as f64 / 1000.0 * (dt / 3600.0)), dt);
        }
    }
    (None, 0.0)
}

fn plausible(wh: f64, covered_s: f64) -> bool {
    covered_s > 0.0 && wh * 3600.0 / covered_s <= 250.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_800_000_000;

    fn batt(acc_e: Option<u64>, acc_p: Option<u64>, acc_n: Option<u64>, on_ac: bool) -> Battery {
        Battery {
            percent: 80.0,
            plugged: on_ac,
            amperage_ma: Some(if on_ac { 0 } else { -2000 }),
            design_mah: Some(4629),
            design_cycles: Some(1000),
            cycles: Some(64),
            acc_energy: acc_e,
            acc_power: acc_p,
            acc_count: acc_n,
            sys_mw: Some(15_000),
            ..Battery::default()
        }
    }

    fn tracker(tag: &str) -> Tracker {
        let dir = std::env::temp_dir().join(format!("barwatch-cycles-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Tracker::new(&dir)
    }

    #[test]
    fn ac_energy_is_converted_to_saved_cycles() {
        let mut t = tracker("ac");
        // 15 W for 300 s = 1.25 Wh per interval, two intervals = 2.5 Wh.
        t.observe(&batt(Some(10_000_000), Some(150_000_000), Some(1000), true), T0);
        t.observe(&batt(Some(11_250_000), Some(154_500_000), Some(1300), true), T0 + 300);
        t.observe(&batt(Some(12_500_000), Some(159_000_000), Some(1600), true), T0 + 600);
        let r = t.report(T0 + 600).unwrap();
        assert!((r.energy_wh - 2.5).abs() < 1e-6, "{}", r.energy_wh);
        assert!((r.saved_cycles - 2.5 / 53.6).abs() < 1e-4);
        assert!((r.avg_ac_w - 15.0).abs() < 0.01);
        assert!((r.ac_hours - 600.0 / 3600.0).abs() < 0.01);
    }

    #[test]
    fn reset_gap_is_not_invented() {
        let mut t = tracker("reset");
        t.observe(&batt(Some(38_000_000), Some(1_000_000), Some(10_000), true), T0);
        t.observe(&batt(Some(100_000), Some(10_000), Some(100), true), T0 + 6 * 3600);
        let r = t.report(T0 + 6 * 3600).unwrap();
        assert_eq!(r.energy_wh, 0.0);
        assert_eq!(r.ac_hours, 0.0);
        assert_eq!(r.reset_gaps, 1);
    }

    #[test]
    fn plugged_but_discharging_is_battery_time() {
        let mut t = tracker("discharge");
        t.observe(&batt(Some(10_000_000), Some(1_000_000), Some(100), false), T0);
        t.observe(&batt(Some(10_000_000), Some(1_000_000), Some(200), false), T0 + 300);
        let r = t.report(T0 + 300).unwrap();
        assert_eq!(r.energy_wh, 0.0);
        assert_eq!(r.ac_hours, 0.0);
    }

    #[test]
    fn totals_survive_a_restart() {
        let mut t = tracker("persist");
        t.observe(&batt(Some(10_000_000), Some(150_000_000), Some(1000), true), T0);
        t.observe(&batt(Some(11_250_000), Some(154_500_000), Some(1300), true), T0 + 300);
        t.save().unwrap();
        let path = t.path().to_path_buf();
        drop(t);
        let dir = path.parent().unwrap();
        let again = Tracker::new(dir);
        let r = again.report(T0 + 300).unwrap();
        assert!((r.energy_wh - 1.25).abs() < 1e-6);
        assert_eq!(r.samples, 2);
    }

    #[test]
    fn a_launch_does_not_credit_the_gap() {
        let mut t = tracker("gap");
        t.observe(&batt(Some(10_000_000), Some(150_000_000), Some(1000), true), T0);
        t.observe(&batt(Some(11_250_000), Some(154_500_000), Some(1300), true), T0 + 300);
        t.save().unwrap();
        let dir = t.path().parent().unwrap().to_path_buf();
        drop(t);
        let mut again = Tracker::new(&dir);
        again.observe(&batt(Some(20_000_000), Some(300_000_000), Some(3000), true), T0 + 3600);
        let r = again.report(T0 + 3600).unwrap();
        assert!((r.energy_wh - 1.25).abs() < 1e-6, "{}", r.energy_wh);
    }

    #[test]
    fn fast_readings_are_ignored() {
        let mut t = tracker("throttle");
        t.observe(&batt(Some(10_000_000), Some(150_000_000), Some(1000), true), T0);
        t.observe(&batt(Some(10_100_000), Some(150_100_000), Some(1010), true), T0 + 5);
        let r = t.report(T0 + 5).unwrap();
        assert_eq!(r.samples, 1);
        assert_eq!(r.energy_wh, 0.0);
    }
}
