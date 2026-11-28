//! Small persisted history: today's network usage and the outage log. Both are tiny JSON
//! files next to the settings, written rarely (never on the sampling path).

use crate::ping;
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

pub const MAX_OUTAGES: usize = 50;

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Local calendar date, `YYYY-MM-DD`.
pub fn local_date(unix: u64) -> String {
    // SAFETY: localtime_r fills a caller-owned struct; both pointers are valid.
    let (y, m, d) = unsafe {
        let t = unix as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
    };
    format!("{y:04}-{m:02}-{d:02}")
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec(v).map_err(io::Error::other)?)?;
    fs::rename(tmp, path)
}

// ---------------------------------------------------------------- usage

/// Network bytes since local midnight.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub date: String,
    pub down: u64,
    pub up: u64,
}

impl Usage {
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_json(path, self)
    }
    /// Adds traffic; a new local day starts from zero.
    pub fn add(&mut self, today: &str, down: u64, up: u64) {
        if self.date != today {
            *self = Usage { date: today.to_string(), down: 0, up: 0 };
        }
        self.down += down;
        self.up += up;
    }
}

// ---------------------------------------------------------------- outages

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Outage {
    pub start: u64,
    /// `None` while the outage is still going on.
    pub end: Option<u64>,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Started,
    Ended { secs: u64 },
}

/// Detects "every host stopped answering" and "something answers again".
#[derive(Default)]
pub struct Outages {
    pub log: Vec<Outage>,
}

/// All targets have at least 3 probes and the latest 3 all failed.
fn all_down(v: &ping::View) -> bool {
    !v.targets.is_empty() && v.targets.iter().all(|t| t.samples >= 3 && t.hist.iter().rev().take(3).all(|h| h.is_none()))
}

impl Outages {
    pub fn load(path: &Path) -> Self {
        let mut log: Vec<Outage> = fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        // An outage that was open when the app stopped has no known end: close it at its start.
        log.iter_mut().for_each(|o| o.end = o.end.or(Some(o.start)));
        Self { log }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_json(path, &self.log)
    }

    pub fn ongoing(&self) -> bool {
        self.log.last().is_some_and(|o| o.end.is_none())
    }

    pub fn observe(&mut self, now: u64, v: &ping::View) -> Option<Event> {
        if !self.ongoing() && all_down(v) {
            self.log.push(Outage { start: now, end: None });
            return Some(Event::Started);
        }
        if self.ongoing() && v.targets.iter().any(|t| t.last.is_some()) {
            let o = self.log.last_mut()?;
            o.end = Some(now);
            let secs = now.saturating_sub(o.start);
            if self.log.len() > MAX_OUTAGES {
                self.log.remove(0);
            }
            return Some(Event::Ended { secs });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(hist: &[Option<f32>]) -> ping::View {
        ping::View {
            targets: vec![ping::Summary {
                host: "h".into(),
                last: hist.last().copied().flatten(),
                samples: hist.len(),
                hist: hist.to_vec(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn usage_rolls_over_at_midnight() {
        let mut u = Usage::default();
        u.add("2026-11-28", 10, 5);
        u.add("2026-11-28", 1, 1);
        assert_eq!((u.down, u.up), (11, 6));
        u.add("2026-11-29", 3, 2);
        assert_eq!((u.date.as_str(), u.down, u.up), ("2026-11-29", 3, 2));
    }

    #[test]
    fn outage_lifecycle() {
        let mut o = Outages::default();
        assert_eq!(o.observe(100, &view(&[Some(1.0), None, None])), None); // only two failures
        assert_eq!(o.observe(110, &view(&[Some(1.0), None, None, None])), Some(Event::Started));
        assert!(o.ongoing());
        assert_eq!(o.observe(120, &view(&[None, None, None, None])), None); // still down, no duplicate
        assert_eq!(o.observe(160, &view(&[None, None, None, Some(9.0)])), Some(Event::Ended { secs: 50 }));
        assert!(!o.ongoing());
        assert_eq!(o.log.len(), 1);
    }

    #[test]
    fn date_has_iso_shape() {
        let d = local_date(unix_now());
        assert_eq!(d.len(), 10);
        assert_eq!(&d[4..5], "-");
    }
}
