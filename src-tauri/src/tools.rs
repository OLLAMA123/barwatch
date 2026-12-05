//! On-demand helpers: traceroute, speed test, per-process network and energy, SMART status,
//! Wi-Fi power, update check, keep-awake. Each one shells out to a system tool (no extra
//! dependencies, no resident code) and only runs when you ask for it.

use crate::settings::normalize_host;
use serde::Serialize;
use serde_json::Value;
use std::{
    io::Read,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// GitHub repository the update check looks at.
pub const REPO: &str = "OLLAMA123/barwatch";

/// Runs a command with a hard timeout and returns its stdout. A command that overruns is
/// killed and whatever it printed so far is returned.
pub fn run_timeout(cmd: &str, args: &[&str], secs: u64) -> Option<String> {
    let mut child = Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let (t0, mut nap) = (Instant::now(), 2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if t0.elapsed() > Duration::from_secs(secs) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            // Quick tools (a 10 ms `nettop` snapshot) return at once; slow ones are polled less.
            Ok(None) => {
                std::thread::sleep(Duration::from_millis(nap));
                nap = (nap * 2).min(50);
            }
            Err(_) => return None,
        }
    }
    reader.join().ok()
}

// ---------------------------------------------------------------- traceroute

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Hop {
    pub n: u32,
    pub ip: Option<String>,
    pub ms: Option<f32>,
}

pub fn parse_traceroute(text: &str) -> Vec<Hop> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let n: u32 = it.next()?.parse().ok()?;
            let ip = it.next().filter(|s| *s != "*").map(str::to_string);
            let ms = it.next().and_then(|v| v.parse().ok());
            Some(Hop { n, ip, ms })
        })
        .collect()
}

pub fn traceroute(host: &str) -> Result<Vec<Hop>, String> {
    let host = normalize_host(host).ok_or("enter a host name or IP address")?;
    let out =
        run_timeout("/usr/sbin/traceroute", &["-n", "-q", "1", "-w", "1", "-m", "24", &host], 45).ok_or("traceroute is not available")?;
    let hops = parse_traceroute(&out);
    if hops.is_empty() {
        Err("no route found".into())
    } else {
        Ok(hops)
    }
}

// ---------------------------------------------------------------- speed test (Apple networkQuality)

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Speed {
    pub down_mbps: f64,
    pub up_mbps: f64,
    /// Round trip on an idle line.
    pub rtt_ms: Option<f64>,
    /// Round trip while downloading / uploading at full speed (60000 / Apple's RPM).
    pub down_lat_ms: Option<f64>,
    pub up_lat_ms: Option<f64>,
    /// Apple's responsiveness, round trips per minute, worst direction (higher is better).
    pub rpm: Option<u32>,
    /// Bufferbloat grade from the worst latency increase under load: A+, A, B, C, D or F.
    pub grade: Option<String>,
    pub iface: Option<String>,
    /// `wifi`, `wired` or `cellular`.
    pub kind: Option<String>,
    /// Data the test used, in MB.
    pub data_mb: f64,
    pub server: Option<String>,
    /// Wi-Fi link speed (Mbit/s), signal (dBm) and band (GHz) during the test.
    pub wifi_link: Option<f64>,
    pub wifi_rssi: Option<i32>,
    pub wifi_band: Option<u8>,
    /// What limits the result, in plain words.
    pub verdict: String,
}

/// Waveform's bufferbloat scale: how much latency grows when the line is busy.
pub fn bloat_grade(extra_ms: f64) -> &'static str {
    match extra_ms {
        x if x < 5.0 => "A+",
        x if x < 30.0 => "A",
        x if x < 60.0 => "B",
        x if x < 200.0 => "C",
        x if x < 400.0 => "D",
        _ => "F",
    }
}

/// Parses `networkQuality -s -c` (sequential: download and upload measured one after the
/// other, so each gets the whole line). Older parallel output (`responsiveness`) works too.
pub fn parse_speed(json: &str) -> Option<Speed> {
    let v: Value = serde_json::from_str(json).ok()?;
    let num = |k: &str| v.get(k).and_then(Value::as_f64);
    let lat = |k: &str| num(k).filter(|r| *r > 0.0).map(|r| 60_000.0 / r);
    let (down_lat_ms, up_lat_ms) = (lat("dl_responsiveness").or_else(|| lat("responsiveness")), lat("ul_responsiveness"));
    let rtt_ms = num("base_rtt");
    let worst = down_lat_ms.into_iter().chain(up_lat_ms).fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))));
    let kind = v.pointer("/other/interface-type").and_then(Value::as_object).and_then(|o| o.keys().next().cloned());
    Some(Speed {
        down_mbps: num("dl_throughput")? / 1e6,
        up_mbps: num("ul_throughput").unwrap_or(0.0) / 1e6,
        rtt_ms,
        down_lat_ms,
        up_lat_ms,
        rpm: worst.map(|w| (60_000.0 / w).round() as u32),
        grade: worst.map(|w| bloat_grade(w - rtt_ms.unwrap_or(0.0)).to_string()),
        iface: v.get("interface_name").and_then(Value::as_str).map(str::to_string),
        kind,
        data_mb: (num("dl_bytes_transferred").unwrap_or(0.0) + num("ul_bytes_transferred").unwrap_or(0.0)) / 1e6,
        server: v.get("test_endpoint").and_then(Value::as_str).map(str::to_string),
        ..Speed::default()
    })
}

/// Explains the result: is Wi-Fi or the internet line the limit, and does latency explode
/// when the line is busy (bufferbloat, what makes calls stutter during an upload).
pub fn verdict(s: &Speed) -> String {
    let mut out = vec![];
    match (s.kind.as_deref(), s.wifi_link) {
        (Some("wifi"), Some(link)) if link > 0.0 => {
            if s.wifi_rssi.is_some_and(|r| r < -70) {
                out.push(format!("Weak Wi-Fi signal ({} dBm) holds this back: move closer to the router.", s.wifi_rssi.unwrap_or(0)));
            } else if s.down_mbps >= link * 0.55 {
                let hint = if s.wifi_band == Some(2) { "switch to 5 or 6 GHz" } else { "move closer or use a cable" };
                out.push(format!("Wi-Fi is the limit (link {link:.0} Mbit/s): {hint} for more."));
            } else {
                out.push(format!("Wi-Fi is not the limit (link {link:.0} Mbit/s): this is what your internet line delivers."));
            }
        }
        (Some("wired"), _) => out.push("Wired connection: this is what your internet line delivers.".into()),
        _ => {}
    }
    if let (Some(g), Some(rtt)) = (s.grade.as_deref(), s.rtt_ms) {
        if matches!(g, "C" | "D" | "F") {
            let (dir, ms) = match (s.down_lat_ms, s.up_lat_ms) {
                (Some(d), Some(u)) if u > d => ("uploading", u),
                (Some(d), _) => ("downloading", d),
                (None, Some(u)) => ("uploading", u),
                _ => ("busy", rtt),
            };
            out.push(format!(
                "Latency jumps from {rtt:.0} to {ms:.0} ms while {dir} (bufferbloat, grade {g}): calls and games lag when the line is busy. Turn on SQM or Smart Queue in the router."
            ));
        } else {
            out.push(format!("Latency stays low under load (grade {g})."));
        }
    }
    out.join(" ")
}

pub fn speed_test() -> Result<Speed, String> {
    let out = run_timeout("/usr/bin/networkQuality", &["-s", "-c"], 120).ok_or("networkQuality is not available (needs macOS 12+)")?;
    let mut s = parse_speed(&out).ok_or_else(|| "the speed test did not finish".to_string())?;
    #[cfg(target_os = "macos")]
    if s.kind.as_deref() == Some("wifi") {
        if let Some(w) = objc2::rc::autoreleasepool(|_| crate::wifi::read()).filter(|w| w.connected()) {
            (s.wifi_link, s.wifi_rssi, s.wifi_band) = (Some(w.tx_rate), Some(w.rssi), Some(w.band));
        }
    }
    s.verdict = verdict(&s);
    Ok(s)
}

// ---------------------------------------------------------------- per-process network and energy

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct NetProc {
    pub name: String,
    pub pid: u32,
    /// Bytes per second since the previous sample (in + out).
    pub bps: f64,
}

/// Two cheap `nettop` snapshots a second apart (about 20 ms of CPU; the old two-sample
/// `nettop -L 2 -s 1` burned about 1.4 s).
pub fn top_net() -> Vec<NetProc> {
    crate::netapps::Tracker::rates(1.0)
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct EnergyProc {
    pub name: String,
    pub pid: u32,
    /// Apple's energy impact score (`top -o power`).
    pub power: f32,
}

pub fn parse_top_power(text: &str) -> Vec<EnergyProc> {
    // Use the last sample: the first one has no deltas yet.
    let Some(start) = text.rfind("PID") else { return vec![] };
    text[start..]
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (pid, power) = (f.first()?.parse().ok()?, f.last()?.parse().ok()?);
            (f.len() >= 3).then(|| EnergyProc { pid, name: f[1..f.len() - 1].join(" "), power })
        })
        .collect()
}

pub fn top_energy() -> Vec<EnergyProc> {
    run_timeout("/usr/bin/top", &["-l", "2", "-n", "6", "-o", "power", "-stats", "pid,command,power"], 15)
        .map(|t| parse_top_power(&t))
        .unwrap_or_default()
}

// ---------------------------------------------------------------- disk health, Wi-Fi power, updates

/// `Verified` / `Failing` / `Not Supported` from `diskutil info`.
pub fn smart_status() -> Option<String> {
    let plist = run_timeout("/usr/sbin/diskutil", &["info", "-plist", "/"], 10)?;
    let i = plist.find("<key>SMARTStatus</key>")?;
    let rest = &plist[i..];
    let (a, b) = (rest.find("<string>")? + 8, rest.find("</string>")?);
    (a < b).then(|| rest[a..b].to_string())
}

/// Device (`en0`) of the Wi-Fi hardware port.
pub fn parse_wifi_device(text: &str) -> Option<String> {
    let mut lines = text.lines();
    while let Some(l) = lines.next() {
        if l.trim() == "Hardware Port: Wi-Fi" {
            return lines.next()?.trim().strip_prefix("Device:").map(|d| d.trim().to_string());
        }
    }
    None
}

pub fn wifi_power(on: bool) -> Result<(), String> {
    let ports = run_timeout("/usr/sbin/networksetup", &["-listallhardwareports"], 5).ok_or("networksetup is not available")?;
    let dev = parse_wifi_device(&ports).ok_or("no Wi-Fi interface found")?;
    let ok = Command::new("/usr/sbin/networksetup")
        .args(["-setairportpower", &dev, if on { "on" } else { "off" }])
        .status()
        .map_err(|e| e.to_string())?
        .success();
    if ok {
        Ok(())
    } else {
        Err("could not switch Wi-Fi".into())
    }
}

/// `1.2.10` > `1.2.9`; a leading `v` and trailing `-beta` are ignored.
pub fn is_newer(latest: &str, current: &str) -> bool {
    let nums = |s: &str| -> Vec<u64> {
        s.trim_start_matches('v').split(['-', '+']).next().unwrap_or("").split('.').filter_map(|p| p.parse().ok()).collect()
    };
    nums(latest) > nums(current)
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Update {
    pub latest: String,
    pub url: String,
    pub newer: bool,
}

pub fn check_update(current: &str) -> Result<Update, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body = run_timeout("/usr/bin/curl", &["-fsSL", "-m", "8", "-H", "Accept: application/vnd.github+json", &url], 12)
        .filter(|b| !b.is_empty())
        .ok_or("no public release found (or offline)")?;
    let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or("unexpected reply from GitHub")?.to_string();
    Ok(Update { newer: is_newer(&tag, current), url: v["html_url"].as_str().unwrap_or("").to_string(), latest: tag })
}

// ---------------------------------------------------------------- self-update

/// The `.app` bundle this binary runs from, if it runs from one.
pub fn own_bundle() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(std::path::Path::to_path_buf)
}

/// The SHA-256 the release lists for `name` (`shasum` format: hash, two spaces, file name).
pub fn sum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, file) = l.split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

fn plist_value(plist: &std::path::Path, key: &str) -> Option<String> {
    let p = plist.to_str()?;
    run_timeout("/usr/bin/plutil", &["-extract", key, "raw", "-o", "-", p], 10).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Installs the latest release over `bundle` when it is newer than `current`. `Ok(None)`: up to
/// date. Nothing is touched unless the download matches the release's SHA-256, passes
/// `codesign --verify`, and matches the app ID and promised version; the old app is put back if the
/// swap fails half way.
pub fn update_bundle(bundle: &std::path::Path, current: &str) -> Result<Option<String>, String> {
    use std::fs;
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body = run_timeout("/usr/bin/curl", &["-q", "-fsSL", "-m", "15", "-H", "Accept: application/vnd.github+json", &url], 20)
        .filter(|b| !b.is_empty())
        .ok_or("could not reach GitHub")?;
    let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or("unexpected reply from GitHub")?.to_string();
    if !is_newer(&tag, current) {
        return Ok(None);
    }
    let asset = |suffix: &str| {
        v["assets"].as_array()?.iter().find_map(|a| {
            let name = a["name"].as_str()?;
            let url = a["browser_download_url"].as_str()?;
            (name.ends_with(suffix) && url.starts_with(&format!("https://github.com/{REPO}/releases/download/")))
                .then(|| (name.to_string(), url.to_string()))
        })
    };
    let (zip_name, zip_url) = asset("-macOS.zip").ok_or("the release has no app download")?;
    let (_, sums_url) = asset("SHA256SUMS.txt").ok_or("the release has no checksums")?;
    if !zip_name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) {
        return Err("unexpected download name".into());
    }
    let parent = bundle.parent().ok_or("unexpected app location")?;
    let dir = std::env::temp_dir().join(format!("barwatch-update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = (|| {
        let zip = dir.join(&zip_name);
        let zip_s = zip.to_str().ok_or("unsupported temporary folder path")?;
        let ok = |cmd: &str, args: &[&str]| {
            Command::new(cmd)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        if !ok("/usr/bin/curl", &["-q", "-fsSL", "--proto", "=https", "-m", "600", "-o", zip_s, &zip_url]) {
            return Err("the download failed".to_string());
        }
        let sums = run_timeout("/usr/bin/curl", &["-q", "-fsSL", "--proto", "=https", "-m", "30", &sums_url], 40).unwrap_or_default();
        let want = sum_for(&sums, &zip_name).ok_or("the release lists no checksum for the download")?;
        let got = run_timeout("/usr/bin/shasum", &["-a", "256", zip_s], 120)
            .and_then(|o| o.split_whitespace().next().map(str::to_ascii_lowercase));
        if got.as_deref() != Some(want.as_str()) {
            return Err("the download does not match the release checksum".into());
        }
        let x = dir.join("x");
        let x_s = x.to_str().ok_or("unsupported temporary folder path")?;
        if !ok("/usr/bin/ditto", &["-x", "-k", zip_s, x_s]) {
            return Err("could not unpack the download".into());
        }
        // The release ZIP keeps this entry so older Barwatch versions can update in place.
        let new_app = x.join("Barwatch.app");
        let new_s = new_app.to_str().ok_or("unexpected archive layout")?;
        if !new_app.is_dir() || !ok("/usr/bin/codesign", &["--verify", "--deep", "--strict", new_s]) {
            return Err("the downloaded app failed its signature check".into());
        }
        let plist = new_app.join("Contents/Info.plist");
        let id = plist_value(&plist, "CFBundleIdentifier");
        let ver = plist_value(&plist, "CFBundleShortVersionString");
        let own_id = plist_value(&bundle.join("Contents/Info.plist"), "CFBundleIdentifier");
        if id.is_none() || id != own_id || ver.as_deref() != Some(tag.trim_start_matches('v')) {
            return Err("the download is not the expected Top Frame version".into());
        }
        // Swap in place, next to the old app (same volume, so the renames are atomic).
        let (staged, old) = (parent.join(".Barwatch-update.app"), parent.join(".Barwatch-previous.app"));
        let _ = fs::remove_dir_all(&staged);
        let _ = fs::remove_dir_all(&old);
        if !ok("/usr/bin/ditto", &[new_s, staged.to_str().ok_or("unsupported app location")?]) {
            return Err(format!("cannot write to {} (install Top Frame somewhere you can write, like Applications)", parent.display()));
        }
        fs::rename(bundle, &old).map_err(|e| e.to_string())?;
        if let Err(e) = fs::rename(&staged, bundle) {
            let _ = fs::rename(&old, bundle);
            return Err(e.to_string());
        }
        let _ = fs::remove_dir_all(&old);
        Ok(Some(tag.clone()))
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

/// Opens `bundle` again once this process has exited (after an update).
pub fn relaunch_after_exit(bundle: &std::path::Path) {
    let _ = Command::new("/bin/sh")
        .args(["-c", "while /bin/kill -0 \"$1\" 2>/dev/null; do /bin/sleep 0.2; done; /usr/bin/open \"$2\"", "relaunch"])
        .arg(std::process::id().to_string())
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

// ---------------------------------------------------------------- keep awake

/// Prevents idle and display sleep for as long as the returned child lives. `-w` makes
/// `caffeinate` exit on its own when this process does.
/// `caffeinate` held for as long as this process lives, or `secs` seconds. `display` also keeps the screen on.
pub fn keep_awake(display: bool, secs: Option<u64>) -> std::io::Result<Child> {
    let mut c = Command::new("/usr/bin/caffeinate");
    c.arg(if display { "-di" } else { "-i" }).args(["-w", &std::process::id().to_string()]);
    if let Some(s) = secs {
        c.args(["-t", &s.to_string()]);
    }
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

// ---------------------------------------------------------------- power helper (LaunchDaemon)

/// launchd label of the power helper; also names its files.
pub const HELPER_LABEL: &str = "io.github.ollama123.barwatch.power";

fn helper_plist() -> String {
    format!("/Library/LaunchDaemons/{HELPER_LABEL}.plist")
}

fn helper_script() -> String {
    format!("/Library/PrivilegedHelperTools/{HELPER_LABEL}.sh")
}

/// Pipe the helper reads commands from. Root's `/var/run`, recreated by the helper at every
/// start and owned by the user who installed it (mode 0600), so only that user can talk to it.
pub fn helper_fifo() -> String {
    format!("/var/run/{HELPER_LABEL}.fifo")
}

/// Puts `text` on the clipboard.
pub fn copy_text(text: &str) -> bool {
    use std::io::Write;
    let Ok(mut c) = Command::new("/usr/bin/pbcopy").stdin(Stdio::piped()).spawn() else { return false };
    let ok = c.stdin.take().is_some_and(|mut i| i.write_all(text.as_bytes()).is_ok());
    c.wait().is_ok_and(|s| s.success()) && ok
}

/// Whether the helper is installed (it then starts with the Mac and needs no password again).
pub fn helper_installed() -> bool {
    std::path::Path::new(&helper_plist()).exists() && std::path::Path::new(&helper_script()).exists()
}

/// Whether the installed helper is this version's (an older one lacks newer lid actions, so
/// arming installs it again).
pub fn helper_current() -> bool {
    std::fs::read_to_string(helper_script()).is_ok_and(|s| s == HELPER)
}

/// Whether the installed helper can run `action`. Only a helper that cannot is replaced, so the
/// password is asked once, not again after every Top Frame update that touches the script.
pub fn helper_supports(action: &str) -> bool {
    std::fs::read_to_string(helper_script()).is_ok_and(|s| script_supports(&s, action))
}

fn script_supports(script: &str, action: &str) -> bool {
    script.contains(&format!(" {action}) "))
}

/// Sends one command line to the helper; `false` when it is not listening.
pub fn helper_send(cmd: &str) -> bool {
    helper_send_to(&helper_fifo(), cmd)
}

fn helper_send_to(path: &str, cmd: &str) -> bool {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    // Non-blocking: opening a pipe nobody reads fails at once instead of hanging.
    std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .and_then(|mut f| f.write_all(format!("{cmd}\n").as_bytes()))
        .is_ok()
}

/// The helper, a LaunchDaemon run by root. It understands eight allow-listed commands and nothing
/// else: `nosleep <pid>` switches sleep off while that process (Barwatch) lives, `sleep`
/// switches it back on, `quit`, and the five lid actions. Sleep is switched back on at every start
/// (boot, crash restart) and as soon as the owning process is gone. An idle helper only runs
/// shell builtins (`read`, `kill`, `case`), so it costs nothing while it waits.
/// `$1` = uid allowed to send commands, `$2` = pipe path.
const HELPER: &str = r#"#!/bin/bash
# Barwatch power helper. Installed and removed from Barwatch's Lid action settings.
U=$1; F=${2:-/var/run/io.github.ollama123.barwatch.power.fifo}
case $U in ''|*[!0-9]*) exit 1;; esac
restore() { /usr/bin/pmset -a disablesleep 0 >/dev/null 2>&1; }
/bin/rm -f "$F"; /usr/bin/mkfifo -m 600 "$F" && /usr/sbin/chown "$U" "$F" || exit 1
exec 3<>"$F"
restore; owner=
while :; do
  if read -t 5 -u 3 c; then
    case $c in
      "nosleep "*) p=${c#nosleep }
        case $p in ''|*[!0-9]*) ;; *) if [ "$owner" != "$p" ]; then owner=$p; /usr/bin/pmset -a disablesleep 1 >/dev/null 2>&1; fi;; esac;;
      sleep) owner=; restore;;
      poweroff) restore; /sbin/shutdown -h now;;
      reboot) restore; /sbin/shutdown -r now;;
      hard) restore; /bin/sync; /sbin/halt -q;;
      hard-restart) restore; /bin/sync; /sbin/reboot -q;;
      nuke) restore; /sbin/halt -nq;;
      quit) restore; exit 0;;
    esac
  fi
  if [ -n "$owner" ] && ! kill -0 "$owner" 2>/dev/null; then owner=; restore; fi
done
"#;

fn helper_plist_xml(uid: u32) -> String {
    let (label, script, fifo) = (HELPER_LABEL, helper_script(), helper_fifo());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key><array><string>/bin/bash</string><string>{script}</string><string>{uid}</string><string>{fifo}</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ProcessType</key><string>Background</string>
</dict></plist>
"#
    )
}

/// Installs the helper with one administrator password. It stays installed (and starts with
/// the Mac), so arming the lid action never asks again.
/// Shell words that write `content` to `path` as root with `mode`. The content travels inside the
/// command (base64: no quotes or shell characters), never through a file in the user's temporary
/// folder that another process of the user could swap while the password dialog waits.
fn root_write(content: &str, path: &str, mode: &str) -> String {
    let b64 = crate::hide::base64(content.as_bytes());
    format!("/bin/echo {b64} | /usr/bin/base64 -D > {path} && /usr/sbin/chown root:wheel {path} && /bin/chmod {mode} {path}")
}

pub fn helper_install() -> Result<(), String> {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let (script, plist) = (helper_script(), helper_plist());
    crate::dns::admin(&format!(
        "/bin/mkdir -p /Library/PrivilegedHelperTools && {} && {} && \
         (/bin/launchctl bootout system/{HELPER_LABEL} 2>/dev/null; true) && \
         /bin/launchctl bootstrap system {plist}",
        root_write(HELPER, &script, "755"),
        root_write(&helper_plist_xml(uid), &plist, "644"),
    ))
    .map_err(|e| if e.contains("-128") { "you cancelled the password dialog".into() } else { e })?;
    // launchd starts it at once; wait for its pipe.
    for _ in 0..40 {
        if helper_send("ping") {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("the helper was installed but did not start".into())
}

/// Removes the helper (one administrator password) and switches sleep back on.
pub fn helper_uninstall() -> Result<(), String> {
    crate::dns::admin(&format!(
        "/bin/launchctl bootout system/{HELPER_LABEL} 2>/dev/null; /bin/rm -f {} {} {}; /usr/bin/pmset -a disablesleep 0",
        helper_plist(),
        helper_script(),
        helper_fifo()
    ))
    .map_err(|e| if e.contains("-128") { "you cancelled the password dialog".into() } else { e })
}

// ---------------------------------------------------------------- lid hook

/// Checks a lid hook before every run: an absolute path to an executable regular file that
/// belongs to you, that other users cannot change, in a folder they cannot swap it in.
pub fn check_hook(raw: &str) -> Result<std::path::PathBuf, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("no script chosen".into());
    }
    if !std::path::Path::new(raw).is_absolute() {
        return Err("use a full path, like /Users/you/bin/before-lid.sh".into());
    }
    let path = std::fs::canonicalize(raw).map_err(|_| "the script does not exist".to_string())?;
    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    let mode = meta.permissions().mode();
    // SAFETY: getuid cannot fail.
    let me = unsafe { libc::getuid() };
    if !meta.is_file() {
        return Err("that is not a file".into());
    }
    if meta.uid() != me {
        return Err("the script must belong to you".into());
    }
    if mode & 0o022 != 0 {
        return Err("other users can change the script (fix: chmod go-w)".into());
    }
    if mode & 0o100 == 0 {
        return Err("the script is not executable (fix: chmod u+x)".into());
    }
    if let Some(dir) = path.parent().and_then(|d| std::fs::metadata(d).ok()) {
        let dm = dir.permissions().mode();
        // A sticky folder (like /tmp) stops others from replacing files they do not own.
        if dm & 0o022 != 0 && dm & 0o1000 == 0 {
            return Err("other users can replace files in the script's folder".into());
        }
    }
    Ok(path)
}

/// Runs the lid hook as you, never as root, with no shell and no arguments, under a hard time
/// limit. It gets its own process group so a timeout also stops anything it started. Output is
/// discarded. `test` sets `BARWATCH_LID_TEST=1` so a script can tell a trial run apart.
pub fn run_hook(raw: &str, action: &str, secs: u32, test: bool) -> Result<String, String> {
    use std::os::unix::process::CommandExt;
    let path = check_hook(raw)?;
    let t0 = Instant::now();
    let mut child = Command::new(&path)
        .env("BARWATCH_LID_ACTION", action)
        .env("LIDKILL_MODE", action)
        .env("BARWATCH_LID_TEST", if test { "1" } else { "0" })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("could not start it ({e})"))?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return match status.code() {
                Some(0) => Ok(format!("finished in {:.1} s", t0.elapsed().as_secs_f32())),
                Some(c) => Err(format!("exited with status {c}")),
                None => Err("was stopped by a signal".into()),
            };
        }
        if t0.elapsed() >= Duration::from_secs(secs.clamp(1, 30).into()) {
            // SAFETY: signals the hook's own process group, created by `process_group(0)`.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.wait();
            return Err(format!("timed out after {secs} s and was stopped"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Sleeps the display (`display`) or the Mac (`sleep`); anything else does nothing.
pub fn power_now(action: &str) -> Result<&'static str, String> {
    let arg = match action {
        "display" => "displaysleepnow",
        "sleep" => "sleepnow",
        other => return Err(format!("unknown power action `{other}`")),
    };
    // `status`, not `spawn`: a spawned child nobody waits for stays a zombie.
    Command::new("/usr/bin/pmset").arg(arg).stdin(Stdio::null()).stdout(Stdio::null()).status().map_err(|e| e.to_string())?;
    Ok(arg)
}

#[cfg(test)]
mod tests {
    #[test]
    fn helper_script_runs_every_lid_action() {
        for a in crate::settings::LID_ACTIONS {
            assert!(super::script_supports(super::HELPER, a), "{a}");
        }
        assert!(!super::script_supports(super::HELPER, "hard-reset"));
    }

    use super::*;

    #[test]
    fn release_checksums_are_matched_by_name() {
        let h = "a".repeat(64);
        let sums = format!("{h}  Barwatch-0.6.0-macOS.dmg\n{}  Barwatch-0.6.0-macOS.zip\n", "B".repeat(64));
        assert_eq!(sum_for(&sums, "Barwatch-0.6.0-macOS.zip"), Some("b".repeat(64)));
        assert_eq!(sum_for(&sums, "Barwatch-0.6.0-macOS.dmg"), Some(h));
        assert_eq!(sum_for(&sums, "other.zip"), None);
        assert_eq!(sum_for("xyz  Barwatch.zip", "Barwatch.zip"), None, "not a SHA-256");
    }

    /// Live end-to-end run against the real latest release, into a throwaway copy of an "old"
    /// bundle: `cargo test -- --ignored --nocapture update_live`.
    #[test]
    #[ignore]
    fn update_live() {
        let dir = std::env::temp_dir().join(format!("bw-update-live-{}", std::process::id()));
        let app = dir.join("Barwatch.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>io.github.ollama123.barwatch</string></dict></plist>"#,
        )
        .unwrap();
        let r = update_bundle(&app, "0.0.1");
        println!("{r:?}");
        let tag = r.unwrap().expect("a newer release");
        let ver = plist_value(&app.join("Contents/Info.plist"), "CFBundleShortVersionString").unwrap();
        assert_eq!(ver, tag.trim_start_matches('v'));
        assert!(app.join("Contents/MacOS/barwatch").exists());
        assert!(!dir.join(".Barwatch-previous.app").exists() && !dir.join(".Barwatch-update.app").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lid_hooks_are_checked_and_time_limited() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = std::env::temp_dir().join(format!("bw-hook-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let script = |name: &str, body: &str, mode: u32| {
            let p = dir.join(name);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
            p.to_string_lossy().into_owned()
        };
        assert!(check_hook("").is_err());
        assert!(check_hook("bin/hook.sh").is_err(), "relative paths are refused");
        assert!(check_hook(&dir.join("missing.sh").to_string_lossy()).is_err());
        assert!(check_hook(&script("plain.sh", "true", 0o644)).is_err(), "not executable");
        assert!(check_hook(&script("open.sh", "true", 0o777)).is_err(), "world-writable");

        let out = dir.join("out.txt");
        let ok = script("ok.sh", &format!("echo \"$BARWATCH_LID_ACTION $LIDKILL_MODE $BARWATCH_LID_TEST\" > '{}'", out.display()), 0o700);
        assert!(run_hook(&ok, "reboot", 5, true).is_ok());
        assert_eq!(fs::read_to_string(&out).unwrap().trim(), "reboot reboot 1");
        assert!(run_hook(&script("fail.sh", "exit 3", 0o700), "poweroff", 5, false).unwrap_err().contains('3'));

        let t0 = Instant::now();
        let slow = script("slow.sh", "sleep 20", 0o700);
        assert!(run_hook(&slow, "poweroff", 1, false).unwrap_err().contains("timed out"));
        assert!(t0.elapsed() < Duration::from_secs(5));
        let _ = fs::remove_dir_all(dir);
    }

    /// Runs the helper script unprivileged (its `pmset` calls just fail) with a private pipe and
    /// only ever sends harmless commands: it must ignore junk, then end on `quit`.
    #[test]
    fn power_helper_ignores_junk_and_quits() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("bw-helper-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("p.fifo").to_string_lossy().into_owned();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let mut h = Command::new("/bin/bash")
            .args(["-c", HELPER, "helper", &uid.to_string(), &fifo])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut sent = false;
        for _ in 0..60 {
            if helper_send_to(&fifo, "ping\nnosleep abc\nnosleep 12x\n$(id)\nquit") {
                sent = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(sent, "helper never opened its pipe");
        let t0 = Instant::now();
        while h.try_wait().unwrap().is_none() {
            assert!(t0.elapsed() < Duration::from_secs(8), "helper ignored quit");
            std::thread::sleep(Duration::from_millis(50));
        }
        let plist = helper_plist_xml(501);
        assert!(plist.contains("<string>501</string>") && plist.contains(HELPER_LABEL));
        let _ = fs::remove_dir_all(dir);
    }

    /// The install command carries the files itself; run its write step unprivileged into a
    /// private folder (chown to root fails, so stop before it) and compare byte for byte.
    #[test]
    fn helper_files_travel_inside_the_install_command() {
        let dir = std::env::temp_dir().join(format!("bw-rootwrite-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (i, content) in [HELPER.to_string(), helper_plist_xml(501), "x".into(), "xy".into()].iter().enumerate() {
            let path = dir.join(format!("f{i}")).to_string_lossy().into_owned();
            let cmd = root_write(content, &path, "644");
            let write = cmd.split(" && ").next().unwrap();
            assert!(!write.contains(['\'', '"', '\\', '$', '`', ';']), "{write}");
            assert!(Command::new("/bin/sh").args(["-c", write]).status().unwrap().success());
            assert_eq!(&std::fs::read_to_string(&path).unwrap(), content);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn traceroute_lines() {
        let t = "traceroute to 1.1.1.1 (1.1.1.1), 24 hops max, 40 byte packets\n 1  192.168.1.1  2.345 ms\n 2  *\n 3  10.0.0.1  15.5 ms\n";
        assert_eq!(
            parse_traceroute(t),
            vec![
                Hop { n: 1, ip: Some("192.168.1.1".into()), ms: Some(2.345) },
                Hop { n: 2, ip: None, ms: None },
                Hop { n: 3, ip: Some("10.0.0.1".into()), ms: Some(15.5) },
            ]
        );
    }

    #[test]
    fn speed_json() {
        let j = r#"{"dl_throughput": 250000000, "ul_throughput": 20000000.5, "responsiveness": 1200, "base_rtt": 18.5}"#;
        let s = parse_speed(j).unwrap();
        assert_eq!((s.down_mbps, s.rpm, s.rtt_ms), (250.0, Some(1200), Some(18.5)));
        assert!(parse_speed("{}").is_none());
        assert!(parse_speed("not json").is_none());
    }

    #[test]
    fn sequential_speed_test_explains_wifi_and_bufferbloat() {
        // Real `networkQuality -s -c` numbers (trimmed): 582/45 Mbit/s, upload RPM 91.
        let j = r#"{"base_rtt":39.26,"dl_responsiveness":424.95,"dl_throughput":582249280,"ul_responsiveness":91.41,
            "ul_throughput":45076880,"dl_bytes_transferred":1166526790,"ul_bytes_transferred":78577665,
            "interface_name":"en0","test_endpoint":"x.aaplimg.com","other":{"interface-type":{"wifi":692}}}"#;
        let mut s = parse_speed(j).unwrap();
        assert_eq!((s.down_mbps.round(), s.up_mbps.round(), s.kind.as_deref()), (582.0, 45.0, Some("wifi")));
        assert_eq!((s.up_lat_ms.unwrap().round(), s.grade.as_deref(), s.rpm), (656.0, Some("F"), Some(91)));
        assert_eq!(s.data_mb.round(), 1245.0);
        (s.wifi_link, s.wifi_rssi, s.wifi_band) = (Some(1441.0), Some(-50), Some(5));
        let v = verdict(&s);
        assert!(v.contains("Wi-Fi is not the limit") && v.contains("while uploading") && v.contains("grade F"), "{v}");
        (s.wifi_link, s.wifi_band) = (Some(866.0), Some(2));
        assert!(verdict(&s).contains("5 or 6 GHz"));
        s.wifi_rssi = Some(-78);
        assert!(verdict(&s).starts_with("Weak Wi-Fi"));
        assert_eq!((bloat_grade(3.0), bloat_grade(45.0), bloat_grade(500.0)), ("A+", "B", "F"));
    }

    #[test]
    fn top_power_table() {
        let t = "PID    COMMAND        POWER\n1  old  1.0 \nVM: x\n\nPID    COMMAND        POWER\n87971  Roblox Player   79.3 \n618    WindowServer   31.7 \n";
        let p = parse_top_power(t);
        assert_eq!(p[0], EnergyProc { pid: 87971, name: "Roblox Player".into(), power: 79.3 });
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn wifi_device_and_versions() {
        let ports = "Hardware Port: Ethernet\nDevice: en5\n\nHardware Port: Wi-Fi\nDevice: en0\nEthernet Address: aa\n";
        assert_eq!(parse_wifi_device(ports).as_deref(), Some("en0"));
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("1.10.0", "1.9.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1.0-beta", "0.1.0"));
    }

    #[test]
    fn timeout_kills_slow_commands() {
        let t0 = Instant::now();
        let out = run_timeout("/bin/sleep", &["5"], 1);
        assert!(out.is_some());
        assert!(t0.elapsed() < Duration::from_secs(3));
        assert_eq!(run_timeout("/bin/echo", &["hi"], 2).as_deref().map(str::trim), Some("hi"));
    }
}
