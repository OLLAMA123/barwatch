//! Process table without spawning anything (libproc), for the keep-awake app trigger and the
//! AI agent trigger.
//!
//! An agent (Claude Code, OpenCode, Kilo Code, Codex...) counts as working while its terminal
//! gets output (every one of them animates a spinner while it works and sits still at its
//! prompt) or while it and everything it started use at least `BUSY_CPU` of a core (tool runs,
//! builds, an agent without a terminal). It is done once it stayed quiet for the idle time.

use std::{
    collections::HashMap,
    ffi::{c_char, CStr},
    time::{Duration, Instant, SystemTime},
};

/// Share of one core (percent) above which an agent and its children count as working. An
/// idle Claude Code session with its MCP servers measured 0.9%.
const BUSY_CPU: f64 = 2.0;
/// Terminal output this recent counts as working (scans run every 5 s).
const TTY_FRESH: Duration = Duration::from_secs(8);
/// `NODEV`: the process has no controlling terminal.
const NO_TTY: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: i32,
    pub ppid: i32,
    /// Executable name, up to 32 characters (`pbi_name`, else `pbi_comm`).
    pub name: String,
    /// Controlling terminal, `NO_TTY` for none.
    pub tdev: u32,
}

extern "C" {
    fn devname(dev: libc::dev_t, kind: libc::mode_t) -> *const c_char;
    fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
}

fn cstr(b: &[c_char]) -> String {
    // SAFETY: both arrays are NUL-padded fixed buffers; `from_bytes_until_nul` stays inside.
    let bytes = unsafe { std::slice::from_raw_parts(b.as_ptr().cast::<u8>(), b.len()) };
    CStr::from_bytes_until_nul(bytes).map(|c| c.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Every process visible to this user: one `proc_listallpids` plus one `proc_pidinfo` each
/// (about a millisecond for 700 processes), instead of one `pgrep` child per app name.
pub fn scan() -> Vec<Proc> {
    let mut pids = vec![0i32; 4096];
    // SAFETY: the buffer holds `len` pids and the size passed is its size in bytes.
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), (pids.len() * 4) as i32) };
    if n <= 0 {
        return vec![];
    }
    pids.truncate(n as usize);
    pids.into_iter()
        .filter(|&p| p > 0)
        .filter_map(|pid| {
            // SAFETY: zeroed POD out-struct of exactly the size passed.
            let mut bi: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
            let r = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut bi as *mut libc::proc_bsdinfo).cast(), size) };
            if r != size {
                return None;
            }
            let name = Some(cstr(&bi.pbi_name)).filter(|s| !s.is_empty()).unwrap_or_else(|| cstr(&bi.pbi_comm));
            Some(Proc { pid, ppid: bi.pbi_ppid as i32, name, tdev: bi.e_tdev })
        })
        .collect()
}

/// Whether any process has one of these names (any case), like `pgrep -ix`.
pub fn any_named(table: &[Proc], names: &[String]) -> bool {
    table.iter().any(|p| names.iter().any(|n| n.eq_ignore_ascii_case(&p.name)))
}

/// Script interpreters an agent may run under (npm-installed CLIs run as `node`).
fn interpreter(name: &str) -> bool {
    matches!(name, "node" | "bun" | "deno") || name.starts_with("python") || name == "ruby"
}

/// The script a `node`/`python` process runs: `argv[1]`, from `KERN_PROCARGS2`.
fn script_of(pid: i32) -> Option<String> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut buf = vec![0u8; 8192];
    let mut len = buf.len();
    // SAFETY: valid MIB and a buffer of `len` bytes.
    let r = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if r != 0 || len < 4 {
        return None;
    }
    // argc, then the executable path, NUL padding, then argv[0], argv[1], ...
    let mut parts = buf[4..len].split(|&b| b == 0).filter(|s| !s.is_empty()).skip(1);
    let _argv0 = parts.next()?;
    parts.map(|a| String::from_utf8_lossy(a).into_owned()).find(|a| !a.starts_with('-'))
}

/// Agent name `proc` runs as, if it is one: the executable name, or for an interpreter the
/// script's file name or package folder (`.../@kilocode/cli/index.js` → `kilocode`).
fn agent_name(p: &Proc, names: &[String]) -> Option<String> {
    if let Some(n) = names.iter().find(|n| **n == p.name) {
        return Some(n.clone());
    }
    if !interpreter(&p.name) {
        return None;
    }
    let script = script_of(p.pid)?;
    let base = script.rsplit('/').next().unwrap_or(&script);
    let stem = base.split('.').next().unwrap_or(base);
    names.iter().find(|n| stem == n.as_str() || script.contains(&format!("/{n}/")) || script.contains(&format!("/@{n}/"))).cloned()
}

/// Display name for a notification.
pub fn label(name: &str) -> String {
    match name {
        "claude" | "claude-code" => "Claude Code",
        "opencode" => "OpenCode",
        "kilo" | "kilocode" => "Kilo Code",
        "codex" => "Codex",
        "gemini" => "Gemini CLI",
        "aider" => "Aider",
        "cursor-agent" => "Cursor Agent",
        "goose" => "Goose",
        "amp" => "Amp",
        "crush" => "Crush",
        "qwen" => "Qwen Code",
        other => other,
    }
    .to_string()
}

fn timebase() -> (u64, u64) {
    static TB: std::sync::OnceLock<(u64, u64)> = std::sync::OnceLock::new();
    *TB.get_or_init(|| {
        let mut tb = [0u32; 2];
        // SAFETY: fills two u32s (numer, denom).
        unsafe { mach_timebase_info(&mut tb) };
        if tb[1] == 0 {
            (1, 1)
        } else {
            (u64::from(tb[0]), u64::from(tb[1]))
        }
    })
}

/// CPU time of a process plus that of its children it already reaped, in nanoseconds.
fn cpu_ns(pid: i32) -> Option<u64> {
    // SAFETY: zeroed POD out-struct of the V2 flavour's size.
    let mut ri: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, (&mut ri as *mut libc::rusage_info_v2).cast()) };
    if r != 0 {
        return None;
    }
    // On Apple silicon these are Mach ticks, not nanoseconds.
    let (n, d) = timebase();
    Some((ri.ri_user_time + ri.ri_system_time + ri.ri_child_user_time + ri.ri_child_system_time) * n / d)
}

/// When a terminal last got output: writing to a tty updates its modification time.
fn tty_written(tdev: u32) -> Option<SystemTime> {
    if tdev == NO_TTY || tdev == 0 {
        return None;
    }
    // SAFETY: devname returns a static buffer or NULL.
    let name = unsafe { devname(tdev as libc::dev_t, libc::S_IFCHR) };
    if name.is_null() {
        return None;
    }
    // SAFETY: non-null, NUL-terminated.
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    std::fs::metadata(format!("/dev/{name}")).and_then(|m| m.modified()).ok()
}

struct Root {
    name: String,
    /// CPU time per process of its tree at the last scan.
    cpu: HashMap<i32, u64>,
    at: Instant,
    /// Last scan that saw it working.
    busy_at: Option<Instant>,
}

/// Agents seen so far, by pid of the top-most agent process.
#[derive(Default)]
pub struct Agents {
    roots: HashMap<i32, Root>,
}

#[derive(serde::Serialize, Clone, Debug, PartialEq)]
pub struct AgentView {
    pub name: String,
    pub pid: i32,
    /// Working right now (within the idle time), not just running.
    pub working: bool,
}

impl Agents {
    /// Updates from a fresh process table. Returns the agents that just finished: they were
    /// working and have now been quiet for `idle`, or they quit.
    pub fn update(&mut self, table: &[Proc], names: &[String], idle: Duration) -> Vec<String> {
        let now = Instant::now();
        let by_pid: HashMap<i32, &Proc> = table.iter().map(|p| (p.pid, p)).collect();
        let mut kids: HashMap<i32, Vec<i32>> = HashMap::new();
        for p in table {
            kids.entry(p.ppid).or_default().push(p.pid);
        }
        let is_agent: HashMap<i32, String> = table.iter().filter_map(|p| agent_name(p, names).map(|n| (p.pid, n))).collect();
        // Top-most agents only: a helper an agent starts under the same name is part of its tree.
        let top = |pid: i32| {
            let mut p = by_pid.get(&pid).map(|p| p.ppid);
            for _ in 0..64 {
                match p {
                    Some(pp) if pp > 1 => {
                        if is_agent.contains_key(&pp) {
                            return false;
                        }
                        p = by_pid.get(&pp).map(|x| x.ppid);
                    }
                    _ => break,
                }
            }
            true
        };
        let mut finished = vec![];
        let was_working = |r: &Root| r.busy_at.is_some_and(|t| now.duration_since(t) < idle);
        // Agents that quit while working are done too.
        self.roots.retain(|pid, r| {
            let alive = is_agent.contains_key(pid);
            if !alive && r.busy_at.is_some() && was_working(r) {
                finished.push(r.name.clone());
            }
            alive
        });
        for (&pid, name) in is_agent.iter().filter(|(pid, _)| top(**pid)) {
            // Its whole tree: tool runs, builds and MCP servers it started.
            let (mut tree, mut stack) = (vec![], vec![pid]);
            while let Some(p) = stack.pop() {
                tree.push(p);
                if tree.len() < 512 {
                    stack.extend(kids.get(&p).into_iter().flatten().copied());
                }
            }
            let cpu: HashMap<i32, u64> = tree.iter().filter_map(|&p| cpu_ns(p).map(|c| (p, c))).collect();
            let tty = by_pid.get(&pid).and_then(|p| tty_written(p.tdev));
            let tty_busy = tty.is_some_and(|t| t.elapsed().is_ok_and(|e| e < TTY_FRESH));
            match self.roots.get_mut(&pid) {
                None => {
                    let busy_at = tty_busy.then_some(now);
                    self.roots.insert(pid, Root { name: name.clone(), cpu, at: now, busy_at });
                }
                Some(r) => {
                    let was = was_working(r);
                    // New processes started since the last scan count in full.
                    let used: u64 = cpu.iter().map(|(p, c)| c.saturating_sub(r.cpu.get(p).copied().unwrap_or(0))).sum();
                    let secs = now.duration_since(r.at).as_secs_f64().max(0.5);
                    let pct = used as f64 / 1e9 / secs * 100.0;
                    if tty_busy || pct >= BUSY_CPU {
                        r.busy_at = Some(now);
                    }
                    (r.cpu, r.at) = (cpu, now);
                    if was && !was_working(r) {
                        finished.push(r.name.clone());
                    }
                }
            }
        }
        finished
    }

    /// Whether any agent is working (busy within `idle`).
    pub fn working(&self, idle: Duration) -> bool {
        self.roots.values().any(|r| r.busy_at.is_some_and(|t| t.elapsed() < idle))
    }

    pub fn view(&self, idle: Duration) -> Vec<AgentView> {
        let mut v: Vec<AgentView> = self
            .roots
            .iter()
            .map(|(&pid, r)| AgentView { name: label(&r.name), pid, working: r.busy_at.is_some_and(|t| t.elapsed() < idle) })
            .collect();
        v.sort_by_key(|a| (!a.working, a.pid));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_sees_this_process_and_its_cpu() {
        let table = scan();
        let me = std::process::id() as i32;
        let p = table.iter().find(|p| p.pid == me).expect("own process in the table");
        assert!(!p.name.is_empty());
        assert!(any_named(&table, std::slice::from_ref(&p.name.to_uppercase())), "case-insensitive app match");
        // Burn a little CPU so the counter moves.
        let t0 = cpu_ns(me).unwrap();
        let mut x = 0u64;
        for i in 0..20_000_000u64 {
            x = x.wrapping_mul(31).wrapping_add(i);
        }
        assert!(x != 1);
        assert!(cpu_ns(me).unwrap() > t0);
    }

    #[test]
    fn agents_match_exact_names_and_track_quiet_ones() {
        let names: Vec<String> = vec!["claude".into()];
        let me = std::process::id() as i32;
        let fake = |pid, ppid, name: &str| Proc { pid, ppid, name: name.into(), tdev: NO_TTY };
        // The desktop app ("Claude") is not the command line ("claude").
        assert_eq!(agent_name(&fake(me, 1, "Claude"), &names), None);
        assert_eq!(agent_name(&fake(me, 1, "claude"), &names).as_deref(), Some("claude"));
        // A child named like its parent is part of the parent's tree, not a second agent.
        let table = vec![fake(me, 1, "claude"), fake(999_999, me, "claude")];
        let mut a = Agents::default();
        assert!(a.update(&table, &names, Duration::from_secs(60)).is_empty());
        assert_eq!(a.roots.len(), 1);
        // Never seen working: quitting is not "finished".
        assert!(a.update(&[], &names, Duration::from_secs(60)).is_empty());
        // Seen working, then gone: finished.
        a.update(&table, &names, Duration::from_secs(60));
        a.roots.values_mut().for_each(|r| r.busy_at = Some(Instant::now()));
        assert!(a.working(Duration::from_secs(60)));
        assert_eq!(a.update(&[], &names, Duration::from_secs(60)), vec!["claude".to_string()]);
        assert_eq!(label("kilocode"), "Kilo Code");
    }

    /// Live: lists the agents running on this Mac and whether they work
    /// (`cargo test -- --ignored live_agents --nocapture`).
    #[test]
    #[ignore]
    fn live_agents() {
        let names: Vec<String> = crate::settings::AGENT_NAMES.iter().map(|s| s.to_string()).collect();
        let mut a = Agents::default();
        let t0 = Instant::now();
        a.update(&scan(), &names, Duration::from_secs(120));
        std::thread::sleep(Duration::from_secs(5));
        let t1 = Instant::now();
        a.update(&scan(), &names, Duration::from_secs(120));
        eprintln!("scan+update took {:?}", t1.elapsed());
        eprintln!("{:?} ({:?})", a.view(Duration::from_secs(120)), t0.elapsed());
    }
}
