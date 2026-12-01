//! Network traffic per app, from `nettop`'s per-connection byte counters.
//!
//! The system's own per-socket statistics (NetworkStatistics) need an Apple-private
//! entitlement, and the kernel's socket list hides other processes' counters from non-root
//! users, so `nettop` (which holds that entitlement) is the only unprivileged source. One
//! snapshot (`-L 1`, no waiting) costs about 10 ms; Top Frame takes one every 5 s while traffic flows, else once a minute.
//!
//! Counters are diffed per connection, not per process: `nettop` forgets a connection once it
//! closes, so per-process totals drop and would hide new traffic. Traffic of connections that
//! open and close between two snapshots is not seen; the dashboard shows it as "Other".

use std::collections::HashMap;

/// One connection line: (pid, key, bytes in, bytes out).
#[derive(Debug, PartialEq)]
pub struct Conn {
    pub pid: u32,
    pub name: String,
    pub key: String,
    pub rx: u64,
    pub tx: u64,
}

fn is_conn(line: &str) -> bool {
    ["tcp4 ", "tcp6 ", "udp4 ", "udp6 "].iter().any(|p| line.starts_with(p))
}

/// Remote end on this Mac: local traffic never touches the network.
fn loopback(conn: &str) -> bool {
    conn.split("<->").nth(1).is_some_and(|r| r.starts_with("127.") || r.starts_with("::1."))
}

/// Parses `nettop -x -n -L 1 -J bytes_in,bytes_out`: a process line (`name.pid,in,out,`)
/// followed by one line per connection (`tcp4 a:1<->b:2,in,out,`). Connections without a
/// remote end (`*:*`) share one key per process, since several look alike.
pub fn parse(text: &str) -> Vec<Conn> {
    let mut out: Vec<Conn> = vec![];
    let mut cur: Option<(u32, String)> = None;
    for line in text.lines().skip_while(|l| !l.starts_with(",bytes_in")).skip(1) {
        let mut f = line.rsplitn(4, ',');
        let (_, tx, rx, head) = (f.next(), f.next(), f.next(), f.next());
        let (Some(tx), Some(rx), Some(head)) = (tx, rx, head) else { continue };
        if !is_conn(head) {
            cur = head.rsplit_once('.').and_then(|(n, p)| Some((p.parse().ok()?, n.to_string())));
            continue;
        }
        let Some((pid, name)) = &cur else { continue };
        if loopback(head) {
            continue;
        }
        let (rx, tx) = (rx.parse().unwrap_or(0u64), tx.parse().unwrap_or(0u64));
        if rx + tx == 0 {
            continue;
        }
        let wild = head.ends_with("<->*:*") || head.ends_with("<->*.*");
        let key = if wild { format!("{pid} {}", &head[..4]) } else { format!("{pid} {head}") };
        match out.iter_mut().find(|c| c.key == key) {
            Some(c) => (c.rx, c.tx) = (c.rx + rx, c.tx + tx),
            None => out.push(Conn { pid: *pid, name: name.clone(), key, rx, tx }),
        }
    }
    out
}

/// Bytes each connection moved since the previous reading. A new connection counts in full; a
/// counter that went down is a new connection reusing the key.
pub fn deltas(prev: &HashMap<String, (u64, u64)>, cur: &[Conn]) -> Vec<(u32, String, u64, u64)> {
    cur.iter()
        .filter_map(|c| {
            let (pr, pt) = prev.get(&c.key).copied().unwrap_or((0, 0));
            let rx = if c.rx >= pr { c.rx - pr } else { c.rx };
            let tx = if c.tx >= pt { c.tx - pt } else { c.tx };
            (rx + tx > 0).then(|| (c.pid, c.name.clone(), rx, tx))
        })
        .collect()
}

pub fn snapshot() -> Option<Vec<Conn>> {
    crate::tools::run_timeout("/usr/bin/nettop", &["-x", "-n", "-L", "1", "-J", "bytes_in,bytes_out"], 5).map(|t| parse(&t))
}

extern "C" {
    fn proc_pidpath(pid: i32, buf: *mut libc::c_void, size: u32) -> i32;
}

fn path_of(pid: i32) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    // SAFETY: buffer of the size passed.
    let n = unsafe { proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

/// The process macOS holds responsible for `pid` (the app behind an XPC helper), if any.
fn responsible(pid: i32) -> Option<i32> {
    type F = unsafe extern "C" fn(i32) -> i32;
    static FN: std::sync::OnceLock<Option<F>> = std::sync::OnceLock::new();
    let f = (*FN.get_or_init(|| {
        // SAFETY: looked up by name in the already loaded libSystem; null when absent.
        let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr()) };
        // SAFETY: the symbol has this signature in every macOS that exports it.
        (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut libc::c_void, F>(p) })
    }))?;
    // SAFETY: plain call by pid.
    let r = unsafe { f(pid) };
    (r > 0 && r != pid).then_some(r)
}

/// Outermost `.app` bundle in a path: `/Applications/Google Chrome.app/.../Helper.app/...` is
/// "Google Chrome".
pub fn app_in_path(path: &str) -> Option<String> {
    path.split('/').find(|c| c.len() > 4 && c.ends_with(".app")).map(|c| c.trim_end_matches(".app").to_string())
}

/// The app a process belongs to: its bundle, the app behind an XPC or system helper (Safari
/// behind WebKit's networking process), or else its own name (`curl`, `softwareupdated`).
pub fn app_name(pid: u32, fallback: &str) -> String {
    let pid = pid as i32;
    let own = path_of(pid);
    if let Some(app) = own.as_deref().and_then(app_in_path) {
        return app;
    }
    let helper = own.as_deref().is_some_and(|p| p.contains(".xpc/") || p.contains(".framework/"));
    if helper {
        if let Some(app) = responsible(pid).and_then(path_of).as_deref().and_then(app_in_path) {
            return app;
        }
    }
    fallback.to_string()
}

/// Running per-app counter: diff of consecutive snapshots, names cached per pid.
#[derive(Default)]
pub struct Tracker {
    prev: Option<HashMap<String, (u64, u64)>>,
    names: HashMap<u32, String>,
}

impl Tracker {
    /// Takes a snapshot and returns the bytes per app since the last one. The first call only
    /// primes the counters: their totals include traffic from before Top Frame was watching.
    pub fn sample(&mut self) -> Vec<(String, u64, u64)> {
        let Some(cur) = snapshot() else { return vec![] };
        let d = self.prev.as_ref().map(|p| deltas(p, &cur)).unwrap_or_default();
        self.prev = Some(cur.iter().map(|c| (c.key.clone(), (c.rx, c.tx))).collect());
        // Forget names of processes that are gone (pids get reused).
        self.names.retain(|pid, _| cur.iter().any(|c| c.pid == *pid));
        let mut per_app: HashMap<String, (u64, u64)> = HashMap::new();
        for (pid, name, rx, tx) in d {
            let app = self.names.entry(pid).or_insert_with(|| app_name(pid, &name)).clone();
            let e = per_app.entry(app).or_default();
            (e.0, e.1) = (e.0 + rx, e.1 + tx);
        }
        per_app.into_iter().map(|(k, (a, b))| (k, a, b)).collect()
    }

    /// Bytes per second per app over `secs`, top 6: the dashboard's "Top network" button.
    pub fn rates(secs: f64) -> Vec<crate::tools::NetProc> {
        let Some(a) = snapshot() else { return vec![] };
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
        let Some(b) = snapshot() else { return vec![] };
        let prev = a.iter().map(|c| (c.key.clone(), (c.rx, c.tx))).collect();
        let mut by_pid: HashMap<u32, (String, u64)> = HashMap::new();
        // Connections that were not there in the first reading count from their start.
        for (pid, name, rx, tx) in deltas(&prev, &b) {
            by_pid.entry(pid).or_insert_with(|| (name, 0)).1 += rx + tx;
        }
        let mut out: Vec<crate::tools::NetProc> =
            by_pid.into_iter().map(|(pid, (name, n))| crate::tools::NetProc { name, pid, bps: n as f64 / secs }).collect();
        out.sort_by(|a, b| b.bps.total_cmp(&a.bps));
        out.truncate(6);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = ",bytes_in,bytes_out,
launchd.1,1149193,0,
tcp4 127.0.0.1:8021<->*:*,,,
udp4 *:67<->*:*,1149193,0,
Google Chrome H.812,900,100,
tcp4 192.168.1.14:58955<->17.57.144.102:443,500,60,
tcp4 192.168.1.14:58956<->17.57.144.103:443,400,40,
udp4 *:*<->*:*,7,0,
udp4 *:*<->*:*,3,0,
node.77,10,10,
tcp4 127.0.0.1:5000<->127.0.0.1:3000,10,10,
";

    #[test]
    fn parses_connections_skips_loopback_and_merges_wildcards() {
        let c = parse(SAMPLE);
        assert_eq!(c.len(), 4, "{c:?}");
        assert_eq!(c[0].key, "1 udp4");
        assert_eq!((c[1].pid, c[1].name.as_str(), c[1].rx, c[1].tx), (812, "Google Chrome H", 500, 60));
        let wild = c.iter().find(|x| x.key == "812 udp4").unwrap();
        assert_eq!(wild.rx, 10, "two look-alike sockets merged");
        assert!(c.iter().all(|x| x.pid != 77), "loopback traffic is not network traffic");
    }

    #[test]
    fn deltas_count_new_and_reused_connections() {
        let first = parse(SAMPLE);
        let prev: HashMap<_, _> = first.iter().map(|c| (c.key.clone(), (c.rx, c.tx))).collect();
        let next = SAMPLE.replace(",500,60,", ",800,60,").replace(",400,40,", ",5,1,");
        let d = deltas(&prev, &parse(&next));
        assert_eq!(d, vec![(812, "Google Chrome H".to_string(), 300, 0), (812, "Google Chrome H".to_string(), 5, 1)]);
    }

    #[test]
    fn app_names_come_from_the_outer_bundle() {
        assert_eq!(app_in_path("/Applications/Google Chrome.app/Contents/Frameworks/X.framework/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper").as_deref(), Some("Google Chrome"));
        assert_eq!(app_in_path("/usr/bin/curl"), None);
        // This test binary is not in a bundle: it keeps its own name.
        assert_eq!(app_name(std::process::id(), "me"), "me");
    }

    /// Live: one real snapshot parses (`cargo test -- --ignored live_nettop`).
    #[test]
    #[ignore]
    fn live_nettop() {
        let mut t = Tracker::default();
        let _ = t.sample();
        std::thread::sleep(std::time::Duration::from_secs(3));
        eprintln!("{:?}", t.sample());
        eprintln!("{:?}", Tracker::rates(1.0));
    }
}
