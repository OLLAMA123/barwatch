//! Tray process: shared state, the sampler thread, status items + native menu, the hide
//! feature, alerts, timer, keep-awake, and the command dispatcher the UI process and the
//! command line talk to over `rpc`.
//!
//! RAM model: this process never loads a web view (the UI is a separate short-lived process,
//! see `ui`), so it stays at roughly 20 MB no matter how often the dashboard was opened.

use crate::{
    agents, alerts, bar, charge, dns, fmt, hide, history, iokit, lid, mouse, ping,
    ping::lock,
    rpc,
    settings::{AwakeSettings, HideSettings, LidSettings, Settings},
    stats, tools, ui, wifi,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    path::PathBuf,
    process::Child,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{
    async_runtime::JoinHandle,
    menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    AppHandle, Manager, RunEvent, Wry,
};
use tauri_plugin_autostart::ManagerExt;

/// Hand freed heap pages back to the OS (macOS libmalloc).
pub fn trim_heap() {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: documented libmalloc call; a null zone means all zones.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

struct MenuParts {
    menu: Menu<Wry>,
    /// Rows (cpu, mem, disk, net, battery, ping) with their last text.
    rows: Mutex<Vec<(MenuItem<Wry>, String)>>,
    pause: CheckMenuItem<Wry>,
    /// Menu bar shows just the numbers (no graphs).
    numbers: CheckMenuItem<Wry>,
    hide: Option<CheckMenuItem<Wry>>,
    awake: CheckMenuItem<Wry>,
    /// Last label of `awake`, so the countdown only touches the menu when it changes.
    awake_text: Mutex<String>,
    awake_lid: CheckMenuItem<Wry>,
    lid_menu: Submenu<Wry>,
    lid_armed: CheckMenuItem<Wry>,
    lid_skip: CheckMenuItem<Wry>,
    lid_cancel: MenuItem<Wry>,
    /// Last (title, armed, skip, pending) shown, so ticks only touch the menu on a change.
    lid_shown: Mutex<(String, bool, bool, bool)>,
}

pub struct AppState {
    /// Behind an `Arc` so the once-per-tick read is a pointer copy, not a deep clone.
    pub cfg: Mutex<Arc<Settings>>,
    cfg_path: PathBuf,
    data_dir: PathBuf,
    snap: Mutex<Arc<stats::Snapshot>>,
    ping: Arc<Mutex<ping::Shared>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Number of open UI processes: the sampler reads the heavy details only while > 0.
    pub ui_open: AtomicUsize,
    pub closed_at: AtomicU64,
    pub trim_in: AtomicU32,
    pub pop_pid: Mutex<Option<u32>>,
    /// The dashboard process is alive but hidden, ready to be shown again.
    pub pop_hidden: AtomicBool,
    /// What a hidden dashboard should show when it comes back: (anchor, module to focus).
    pub ui_req: Mutex<Option<ui::Reopen>>,
    pub set_pid: Mutex<Option<u32>>,
    sampler: OnceLock<thread::Thread>,
    pub procs: Mutex<Option<stats::Procs>>,
    menu: OnceLock<MenuParts>,
    pub bar: Mutex<bar::Bar>,
    /// Bumped on every manual hide/reveal so a stale auto-rehide timer can tell it was overtaken.
    hide_gen: AtomicU64,
    hover_gen: AtomicU64,
    timer: Mutex<Option<(Instant, u64)>>,
    awake: Mutex<Option<Child>>,
    awake_rt: Mutex<AwakeRt>,
    lid: Mutex<LidRt>,
    /// Last sleep state sent to the power helper, and when (`None`: unknown, send again).
    nosleep: Mutex<Option<(bool, Instant)>>,
    helper_starting: AtomicBool,
    alerts: Mutex<alerts::Engine>,
    outages: Mutex<history::Outages>,
    dns_applied: Mutex<Option<String>>,
    dns_restore: Mutex<Option<String>>,
    started: Instant,
}

impl AppState {
    pub fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
    pub fn wake(&self) {
        if let Some(t) = self.sampler.get() {
            t.unpark();
        }
    }
}

// ------------------------------------------------------------------ menu rows

fn menu_rows(cfg: &Settings, s: &stats::Snapshot, v: &ping::View) -> Vec<String> {
    let batt = match &s.battery {
        Some(b) => format!(
            "Battery    {}{}",
            fmt::pct(b.percent),
            if b.charging {
                " · charging"
            } else if b.plugged {
                " · plugged in"
            } else {
                ""
            }
        ),
        None => "Battery    —".into(),
    };
    let saved = match &s.cycles {
        Some(c) => format!("Avoided    {:.2} cycles · {:.0}/30 d", c.saved_cycles, c.per_30d),
        None => "Avoided    —".into(),
    };
    let best =
        v.targets.iter().filter(|t| t.last.is_some()).min_by(|a, b| a.last.partial_cmp(&b.last).unwrap_or(std::cmp::Ordering::Equal));
    let ping = match best {
        Some(t) => format!("Ping    {} · {} · loss {:.0}%", fmt::ms(t.last.unwrap_or(0.0)), t.host, t.loss),
        None => format!("Ping    {}", bar::ping_text(cfg, v).unwrap_or_else(|| "off".into())),
    };
    vec![
        format!("CPU    {}", fmt::pct(s.cpu)),
        format!("Memory    {} of {}", fmt::gb(s.mem_used), fmt::gb(s.mem_total)),
        format!("Disk    {} of {}", fmt::gb(s.disk_used), fmt::gb(s.disk_total)),
        format!("Network    ↓ {}/s   ↑ {}/s", fmt::rate(s.net_down), fmt::rate(s.net_up)),
        batt,
        saved,
        ping,
    ]
}

/// Menu rows are updated here; the status item widgets are drawn and pushed on the main thread.
fn refresh(app: &AppHandle, st: &AppState, cfg: &Arc<Settings>, s: Arc<stats::Snapshot>, v: ping::View, ctx: bar::Ctx) {
    if let Some(m) = st.menu.get() {
        for ((item, last), text) in lock(&m.rows).iter_mut().zip(menu_rows(cfg, &s, &v)) {
            if *last != text {
                let _ = item.set_text(&text);
                *last = text;
            }
        }
    }
    let (a, cfg) = (app.clone(), Arc::clone(cfg));
    let _ = app.run_on_main_thread(move || {
        let st = a.state::<AppState>();
        bar::update(&mut lock(&st.bar), &cfg, &s, &v, &ctx);
    });
}

// ------------------------------------------------------------------ timer, keep-awake

/// (seconds left, seconds in total) while the timer runs. Reading never clears an ended timer:
/// the task that finishes it does, and it only says "finished" if the timer is still there.
fn timer_left(st: &AppState) -> Option<(u64, u64)> {
    timer_left_of(&st.timer)
}

fn timer_left_of(timer: &Mutex<Option<(Instant, u64)>>) -> Option<(u64, u64)> {
    let (end, total) = (*lock(timer))?;
    let left = secs_until(end);
    (left > 0).then_some((left, total))
}

fn timer_start(app: &AppHandle, secs: u64) {
    let st = app.state::<AppState>();
    let end = Instant::now() + Duration::from_secs(secs);
    *lock(&st.timer) = Some((end, secs));
    st.wake();
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(secs)).await;
        let st = a.state::<AppState>();
        let still_ours = lock(&st.timer).is_some_and(|(e, _)| e == end);
        if still_ours {
            *lock(&st.timer) = None;
            alerts::notify("Timer finished", &format!("Your {} timer is up.", span(secs)));
            st.wake();
        }
    });
}

fn timer_stop(st: &AppState) {
    *lock(&st.timer) = None;
    st.wake();
}

fn awake_on(st: &AppState) -> bool {
    let mut a = lock(&st.awake);
    if let Some(child) = a.as_mut() {
        if child.try_wait().ok().flatten().is_some() {
            *a = None;
        }
    }
    a.is_some()
}

/// Bookkeeping for keep-awake sessions.
#[derive(Default)]
struct AwakeRt {
    active: bool,
    by_trigger: bool,
    /// Triggers stay quiet after a manual stop or the low-battery limit, until their condition clears.
    blocked: bool,
    /// The block came from the low-battery limit: plugging in lifts it too.
    blocked_by_battery: bool,
    end: Option<Instant>,
    started: Option<Instant>,
    sessions: u32,
    total_secs: u64,
    /// Last process scan (app and agent triggers); one runs at most every 5 s.
    scan_at: Option<Instant>,
    /// An app from the trigger list was running at the last scan.
    apps_seen: bool,
    /// AI coding agents seen at the scans, and whether each is working.
    agents: agents::Agents,
    /// Last time the network moved faster than the download trigger's threshold.
    net_busy_at: Option<Instant>,
    /// Why the running trigger session runs ("Claude Code is working").
    why: String,
    /// The password dialog was cancelled: this session runs without lid-closed mode.
    lid_refused: bool,
}

fn span(secs: u64) -> String {
    match secs {
        s if s < 3600 => format!("{} min", s.div_ceil(60)),
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// Seconds left of a timed session.
fn awake_left(st: &AppState) -> Option<u64> {
    if !awake_on(st) {
        return None;
    }
    let end = lock(&st.awake_rt).end?;
    Some(end.saturating_duration_since(Instant::now()).as_secs_f64().ceil() as u64)
}

fn sync_awake_menu(st: &AppState) {
    if let Some(m) = st.menu.get() {
        let _ = m.awake.set_checked(awake_on(st));
    }
}

/// "Keep Mac awake · 25 min left" while a timed session runs.
fn sync_awake_text(st: &AppState) {
    let Some(m) = st.menu.get() else { return };
    let text = awake_left(st).map_or_else(|| "Keep Mac awake".to_string(), |s| format!("Keep Mac awake · {} left", span(s)));
    let mut last = lock(&m.awake_text);
    if *last != text {
        let _ = m.awake.set_text(&text);
        *last = text;
    }
}

fn awake_kill(st: &AppState) {
    if let Some(mut c) = lock(&st.awake).take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

// ------------------------------------------------------------------ sleep with the lid closed

/// Sleep must stay off while the lid action is armed (it acts with the lid shut) or while a
/// keep-awake session you started should survive closing the lid.
fn want_nosleep(st: &AppState) -> bool {
    let (awake_lid, agent_lid, idle) = {
        let c = lock(&st.cfg);
        (c.awake.lid, c.awake.agents && c.awake.agent_lid, agent_idle(&c.awake))
    };
    lock(&st.lid).armed || {
        let rt = lock(&st.awake_rt);
        !rt.lid_refused && (awake_lid && rt.active && !rt.by_trigger || agent_lid && rt.agents.working(idle))
    }
}

/// Brings `pmset disablesleep` in line with `want_nosleep` through the power helper. The first
/// time it is ever needed the helper is installed (one password dialog, on its own thread); after
/// that it starts with the Mac and nothing asks again. Cheap when nothing changed, so the sampler
/// calls it every tick; while sleep should stay off it repeats itself every 30 s, so a helper
/// that restarted (and so switched sleep back on) catches up. The helper ignores repeats.
fn sync_nosleep(app: &AppHandle) {
    let st = app.state::<AppState>();
    if st.helper_starting.load(Relaxed) {
        return;
    }
    let want = want_nosleep(&st);
    {
        let mut last = lock(&st.nosleep);
        let due = last.is_none_or(|(w, t)| w != want || want && t.elapsed() >= Duration::from_secs(30));
        if !due {
            return;
        }
        let cmd = if want { format!("nosleep {}", std::process::id()) } else { "sleep".to_string() };
        if tools::helper_send(&cmd) || !want {
            // Nothing listening and nothing to switch off: sleep is already normal.
            *last = Some((want, Instant::now()));
            return;
        }
    }
    if tools::helper_installed() {
        return; // installed but restarting: launchd brings it back, the next tick retries
    }
    if !lock(&st.lid).armed {
        // Keep-awake asks for the helper when its lid option is switched on (`set_awake_lid`),
        // never in the middle of starting a session.
        lock(&st.awake_rt).lid_refused = true;
        return;
    }
    st.helper_starting.store(true, Relaxed);
    let a = app.clone();
    thread::spawn(move || {
        let st = a.state::<AppState>();
        if let Err(e) = tools::helper_install() {
            if std::mem::take(&mut lock(&st.lid).armed) {
                lid_log(&st, format!("not armed: {e}"));
                lid_save_armed(&st, false);
                sync_lid_menu(&st, true);
            }
            lock(&st.awake_rt).lid_refused = true;
            alerts::notify("Sleep was not changed", &format!("Closing the lid sleeps the Mac as usual ({e})."));
        } else {
            lid_log(&st, "power helper installed: no more password prompts");
            lid_remember(&st);
        }
        *lock(&st.nosleep) = None;
        st.helper_starting.store(false, Relaxed);
        sync_nosleep(&a);
    });
}

/// Edits the settings under their lock and saves them; returns what `f` returns.
fn update_cfg<R>(st: &AppState, f: impl FnOnce(&mut Settings) -> R) -> R {
    let mut g = lock(&st.cfg);
    let c = Arc::make_mut(&mut g);
    let r = f(c);
    let _ = c.save(&st.cfg_path);
    r
}

/// Remembers whether the lid action is armed, so it comes back armed after a restart.
fn lid_save_armed(st: &AppState, on: bool) {
    if lock(&st.cfg).lid.armed != on {
        update_cfg(st, |c| c.lid.armed = on);
    }
}

/// Switches "keep awake with the lid closed" (or its AI-agent twin) on or off. Turning it on
/// installs the power helper first when it is missing: one password dialog, right then, instead of
/// one at every session. Blocking (waits for the dialog); never call it on the main thread.
fn set_awake_lid(app: &AppHandle, agents: bool, on: bool) -> Result<bool, String> {
    let st = app.state::<AppState>();
    if on && !tools::helper_installed() {
        if st.helper_starting.swap(true, Relaxed) {
            return Err("the power helper is being installed; try again in a moment".into());
        }
        let res = tools::helper_install();
        st.helper_starting.store(false, Relaxed);
        res?;
        *lock(&st.nosleep) = None;
    }
    update_cfg(&st, |c| *(if agents { &mut c.awake.agent_lid } else { &mut c.awake.lid }) = on);
    lock(&st.awake_rt).lid_refused = false;
    if let Some(m) = st.menu.get().filter(|_| !agents) {
        let _ = m.awake_lid.set_checked(on);
    }
    sync_nosleep(app);
    Ok(on)
}

fn awake_lid_toggle(app: &AppHandle) {
    let st = app.state::<AppState>();
    let on = !lock(&st.cfg).awake.lid;
    if let Some(m) = st.menu.get() {
        let _ = m.awake_lid.set_checked(lock(&st.cfg).awake.lid); // a click flips the check; the setting decides
    }
    let a = app.clone();
    thread::spawn(move || {
        if let Err(e) = set_awake_lid(&a, false, on) {
            alerts::notify("Keep awake with the lid closed stays off", &format!("It needs your password once ({e})."));
        }
    });
}

// ------------------------------------------------------------------ lid action (Lidkill)

/// Runtime state of the lid action. Arming is deliberately not saved: it needs the
/// administrator password, so it only comes back at launch when `arm_at_launch` says so.
#[derive(Default)]
struct LidRt {
    armed: bool,
    /// Timed arm: disarm at this instant.
    until: Option<Instant>,
    skip_next: bool,
    /// Countdown running: the action fires at this instant unless the lid opens.
    pending: Option<Instant>,
    /// Bumped whenever a countdown starts or is cancelled, so a stale one cannot fire.
    gen: u64,
    log: VecDeque<String>,
    /// `lid test`: lid changes are logged (nothing runs) until then.
    test_until: Option<Instant>,
    /// The running countdown is a preview: it ends without doing anything.
    preview: bool,
    /// The Lid Page window's process.
    page: Option<std::process::Child>,
}

fn lid_action_name(action: &str) -> &'static str {
    match action {
        "reboot" => "restart",
        "hard" => "hard shut down",
        "hard-restart" => "hard restart",
        "nuke" => "cut power (no disk flush)",
        _ => "power off",
    }
}

fn lid_log(st: &AppState, msg: impl Into<String>) {
    let line = format!("{}  {}", chrono::Local::now().format("%H:%M:%S"), msg.into());
    let mut rt = lock(&st.lid);
    if rt.log.len() == 30 {
        rt.log.pop_front();
    }
    rt.log.push_back(line);
}

fn secs_until(t: Instant) -> u64 {
    t.saturating_duration_since(Instant::now()).as_secs_f64().ceil() as u64
}

/// Updates the "Lid Action" submenu; `force` after a click, because a check item toggles itself.
fn sync_lid_menu(st: &AppState, force: bool) {
    let Some(m) = st.menu.get() else { return };
    let (armed, skip, pending, until) = {
        let rt = lock(&st.lid);
        (rt.armed, rt.skip_next, rt.pending, rt.until)
    };
    let action = lid_action_name(&lock(&st.cfg).lid.action);
    let title = match (pending, until) {
        (Some(at), _) if lock(&st.lid).preview => format!("Lid Action · preview {} s", secs_until(at)),
        (Some(at), _) => format!("Lid Action · {action} in {} s", secs_until(at)),
        _ if !armed => "Lid Action".to_string(),
        (_, Some(u)) => format!("Lid Action · armed, {} left", span(secs_until(u))),
        _ => "Lid Action · armed".to_string(),
    };
    let now = (title, armed, skip, pending.is_some());
    let mut shown = lock(&m.lid_shown);
    if force || *shown != now {
        let _ = m.lid_menu.set_text(&now.0);
        let _ = m.lid_armed.set_checked(armed);
        let _ = m.lid_skip.set_checked(skip);
        let _ = m.lid_cancel.set_enabled(now.3);
        *shown = now;
    }
}

/// Why a lid close should be ignored right now, if it should.
fn lid_blocked(cfg: &LidSettings) -> Option<String> {
    if cfg.when != "any" {
        // Read fresh: the sampler's copy can be a minute old on battery.
        if let Some(b) = iokit::battery() {
            if b.plugged != (cfg.when == "ac") {
                return Some(if b.plugged { "on the power adapter".into() } else { "on battery".into() });
            }
        }
    }
    if cfg.ignore_external && lid::external_displays() > 0 {
        return Some("an external display is connected".into());
    }
    None
}

/// Runs the action: first the optional hook (as you, time-limited, on its own thread so the
/// lid thread and the async workers never wait for it), then the power command either way.
fn lid_fire(app: &AppHandle, cfg: &LidSettings) {
    let st = app.state::<AppState>();
    let name = lid_action_name(&cfg.action);
    let hook = cfg.hook_enabled && !cfg.hook.is_empty();
    if cfg.dry_run {
        let also = if hook { " (the hook is not run in a dry run)" } else { "" };
        lid_log(&st, format!("dry run: would {name} now{also}"));
        alerts::notify("Lid action (dry run)", &format!("Would {name} now. Turn off dry run to do it for real."));
    } else if hook {
        let (a, cfg) = (app.clone(), cfg.clone());
        thread::spawn(move || {
            let st = a.state::<AppState>();
            lid_log(&st, format!("running hook {}", cfg.hook));
            lid_log(
                &st,
                match tools::run_hook(&cfg.hook, &cfg.action, cfg.hook_timeout_s, false) {
                    Ok(msg) => format!("hook {msg}"),
                    Err(e) => format!("hook {e}; going ahead"),
                },
            );
            lid_power(&st, &cfg);
        });
    } else {
        lid_power(&st, cfg);
    }
}

fn lid_power(st: &AppState, cfg: &LidSettings) {
    let name = lid_action_name(&cfg.action);
    if tools::helper_send(&cfg.action) {
        lid_log(st, format!("{name} now"));
    } else {
        lid_log(st, format!("could not {name}: the power helper did not answer"));
        alerts::notify("Lid action failed", "The power helper did not answer. Reinstall it in Settings › Lid action.");
    }
}

/// Every lid change, on the `bw-lid` thread.
fn lid_event(app: &AppHandle, closed: bool) {
    let st = app.state::<AppState>();
    let cfg = lock(&st.cfg).lid.clone();
    let testing = {
        let mut rt = lock(&st.lid);
        rt.test_until = rt.test_until.filter(|u| Instant::now() < *u);
        rt.test_until.is_some() && !rt.armed
    };
    if testing {
        let name = lid_action_name(&cfg.action);
        let msg = match (closed, lid_blocked(&cfg)) {
            (false, _) => "test: lid opened".to_string(),
            (true, Some(why)) => format!("test: lid closed, would be ignored ({why})"),
            (true, None) => format!("test: lid closed, would {name} after {} s", lid_secs(&cfg)),
        };
        lid_log(&st, msg);
        return;
    }
    if !closed {
        if !cfg.cancel_on_open && lock(&st.lid).pending.is_some() {
            lid_log(&st, "lid opened: the countdown keeps running (cancel it from the menu)");
            return;
        }
        let cancelled = lid_stop_countdown(&st);
        if cancelled {
            lid_log(&st, "lid opened: countdown cancelled");
            sync_lid_menu(&st, false);
        }
        return;
    }
    if !lock(&st.lid).armed {
        return;
    }
    if std::mem::take(&mut lock(&st.lid).skip_next) {
        lid_log(&st, "lid closed: skipped once as asked");
        sync_lid_menu(&st, false);
        return;
    }
    if let Some(why) = lid_blocked(&cfg) {
        lid_log(&st, format!("lid closed: ignored, {why}"));
        return;
    }
    if lid_secs(&cfg) == 0 {
        lid_fire(app, &cfg);
        return;
    }
    lid_countdown(app, &cfg, false);
}

/// Countdown length: the Lid Page's own (it needs time to be read), else the delay.
fn lid_secs(cfg: &LidSettings) -> u32 {
    if lid_page_on(cfg) {
        cfg.page_secs
    } else {
        cfg.delay_s
    }
}

fn lid_page_on(cfg: &LidSettings) -> bool {
    cfg.page_enabled && crate::settings::valid_page_url(&cfg.page_url)
}

/// Ends a running countdown (and its Lid Page); true if one was running.
fn lid_stop_countdown(st: &AppState) -> bool {
    let mut rt = lock(&st.lid);
    rt.gen += 1;
    rt.preview = false;
    if let Some(mut c) = rt.page.take() {
        let _ = c.kill();
        thread::spawn(move || c.wait());
    }
    rt.pending.take().is_some()
}

/// Opens the Lid Page: the site with the countdown on top, in its own short-lived process.
fn lid_open_page(st: &AppState, cfg: &LidSettings, secs: u32, preview: bool) {
    let Ok(exe) = std::env::current_exe() else { return };
    let child = std::process::Command::new(exe)
        .args(["--lidpage", &cfg.page_url, &secs.to_string(), if preview { "preview" } else { lid_action_name(&cfg.action) }])
        .env("BARWATCH_SOCK", rpc::socket_path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn();
    match child {
        Ok(c) => lock(&st.lid).page = Some(c),
        Err(e) => lid_log(st, format!("could not open the lid page: {e}")),
    }
}

/// Starts the countdown to the action; a `preview` shows it (menu, Lid Page) and does nothing.
fn lid_countdown(app: &AppHandle, cfg: &LidSettings, preview: bool) {
    let st = app.state::<AppState>();
    lid_stop_countdown(&st);
    let secs = lid_secs(cfg).max(1);
    let delay = Duration::from_secs(secs.into());
    let gen = {
        let mut rt = lock(&st.lid);
        rt.gen += 1;
        rt.pending = Some(Instant::now() + delay);
        rt.preview = preview;
        rt.gen
    };
    let name = lid_action_name(&cfg.action);
    lid_log(
        &st,
        if preview { format!("preview: {name} in {secs} s (nothing will happen)") } else { format!("lid closed: {name} in {secs} s") },
    );
    if lid_page_on(cfg) {
        lid_open_page(&st, cfg, secs, preview);
    }
    if cfg.notify && !preview {
        let how = if cfg.cancel_on_open { "Open the lid to cancel." } else { "Cancel it from the menu." };
        alerts::notify_sound("Lid closed", &format!("Top Frame will {name} in {secs} s. {how}"), cfg.sound);
    }
    sync_lid_menu(&st, false);
    st.wake();
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        let st = a.state::<AppState>();
        let preview = {
            let mut rt = lock(&st.lid);
            if rt.gen != gen || rt.pending.take().is_none() || !(rt.armed || rt.preview) {
                return;
            }
            std::mem::take(&mut rt.preview)
        };
        sync_lid_menu(&st, false);
        let cfg = lock(&st.cfg).lid.clone();
        if preview {
            lid_stop_countdown(&st);
            lid_log(&st, format!("preview ended: would {} now", lid_action_name(&cfg.action)));
            return;
        }
        // Check again at the moment of action: settings, the lid itself and the conditions.
        if cfg.cancel_on_open && lid::closed() == Some(false) {
            lid_log(&st, "lid is open: cancelled");
            lid_stop_countdown(&st);
        } else if let Some(why) = lid_blocked(&cfg) {
            lid_log(&st, format!("cancelled, {why}"));
            lid_stop_countdown(&st);
        } else {
            lid_fire(&a, &cfg);
        }
    });
}

/// Starts watching the lid; false on a Mac without one.
fn lid_watch(app: &AppHandle) -> bool {
    let a = app.clone();
    let has = lid::has_lid();
    if has {
        lid::watch(move |closed| lid_event(&a, closed));
    }
    has
}

/// `lid test [seconds]`: logs lid changes and what would happen, runs nothing, needs no helper.
fn lid_test(app: &AppHandle, secs: u64) -> Result<(), String> {
    let st = app.state::<AppState>();
    if !lid_watch(app) {
        return Err("this Mac has no lid".into());
    }
    lock(&st.lid).test_until = Some(Instant::now() + Duration::from_secs(secs));
    lid_log(&st, format!("test for {secs} s: close and open the lid, nothing will run (the Mac may sleep as usual)"));
    Ok(())
}

/// Plain-text state for a bug report (`lid report`, "Copy diagnostic report").
fn lid_report(st: &AppState) -> String {
    let cfg = lock(&st.cfg).lid.clone();
    let v = lid_view(st);
    let mut t = format!(
        "Top Frame {} lid report\nmacOS {}\nlid: {}  closed now: {:?}  external displays: {}\npower helper installed: {}  current: {}\narmed: {}  left: {:?}  countdown: {:?}  skip next: {}\n",
        env!("CARGO_PKG_VERSION"),
        sysinfo::System::long_os_version().unwrap_or_default(),
        if v.supported { "yes" } else { "no" },
        lid::closed(),
        lid::external_displays(),
        v.helper,
        tools::helper_current(),
        v.armed,
        v.armed_left,
        v.pending_left,
        v.skip_next,
    );
    t += &format!(
        "action: {}  delay: {} s  when: {}  ignore external: {}  cancel on open: {}  notify: {} (sound {})  dry run: {}  hook: {}  lid page: {} ({} s)\n\nlog (newest first):\n",
        cfg.action, cfg.delay_s, cfg.when, cfg.ignore_external, cfg.cancel_on_open, cfg.notify, cfg.sound, cfg.dry_run, cfg.hook_enabled, cfg.page_enabled, cfg.page_secs
    );
    for l in v.log {
        t += &l;
        t.push('\n');
    }
    t
}

/// Arms the lid action, for `secs` or until disarmed.
fn lid_arm(app: &AppHandle, secs: Option<u64>) -> Result<(), String> {
    let st = app.state::<AppState>();
    if !lid_watch(app) {
        sync_lid_menu(&st, true);
        return Err("this Mac has no lid".into());
    }
    // A helper too old for the chosen action is replaced (one password prompt); any other keeps
    // working, so the password is only ever asked the first time.
    let action = lock(&st.cfg).lid.action.clone();
    if tools::helper_installed() && !tools::helper_supports(&action) && !st.helper_starting.swap(true, Relaxed) {
        let a = app.clone();
        thread::spawn(move || {
            let st = a.state::<AppState>();
            lid_log(
                &st,
                match tools::helper_install() {
                    Ok(()) => "power helper updated".to_string(),
                    Err(e) => format!("power helper not updated ({e}): newer lid actions may not run"),
                },
            );
            *lock(&st.nosleep) = None;
            st.helper_starting.store(false, Relaxed);
            sync_nosleep(&a);
        });
    }
    {
        let mut rt = lock(&st.lid);
        rt.armed = true;
        rt.until = secs.map(|s| Instant::now() + Duration::from_secs(s));
    }
    // Armed until stopped survives restarts; a timed arm does not.
    lid_save_armed(&st, secs.is_none());
    lid_remember(&st);
    lid_log(
        &st,
        match secs {
            Some(s) => format!("armed for {}: closing the lid will {}", span(s), lid_action_name(&action)),
            None => format!("armed: closing the lid will {}", lid_action_name(&action)),
        },
    );
    sync_lid_menu(&st, true);
    sync_nosleep(app);
    st.wake();
    Ok(())
}

/// Marks that the lid action was armed with the power helper in place: from then on it arms
/// itself at every launch, with no password (the helper needs none).
fn lid_auto_file(st: &AppState) -> std::path::PathBuf {
    st.data_dir.join("lid-auto-arm")
}

fn lid_remember(st: &AppState) {
    if lock(&st.lid).armed && tools::helper_installed() {
        let _ = std::fs::write(lid_auto_file(st), "");
    }
}

fn lid_disarm(app: &AppHandle, why: &str) {
    let st = app.state::<AppState>();
    {
        let mut rt = lock(&st.lid);
        if !rt.armed {
            drop(rt);
            sync_lid_menu(&st, true);
            return;
        }
        rt.armed = false;
        rt.until = None;
    }
    lid_stop_countdown(&st);
    lid_save_armed(&st, false);
    lid_log(&st, format!("disarmed ({why})"));
    sync_lid_menu(&st, true);
    sync_nosleep(app);
    st.wake();
}

fn lid_skip(app: &AppHandle, on: bool) {
    let st = app.state::<AppState>();
    lock(&st.lid).skip_next = on;
    lid_log(&st, if on { "the next lid close will be ignored" } else { "skip cleared" });
    sync_lid_menu(&st, true);
}

fn lid_cancel(app: &AppHandle) {
    let st = app.state::<AppState>();
    if lid_stop_countdown(&st) {
        lid_log(&st, "countdown cancelled from the menu");
    }
    sync_lid_menu(&st, true);
}

/// Once per sampler tick: the arm timer and the menu countdown.
fn lid_tick(app: &AppHandle, st: &AppState) {
    if lock(&st.lid).until.is_some_and(|u| Instant::now() >= u) {
        lid_disarm(app, "the arm timer ended");
        alerts::notify("Lid action disarmed", "The arm timer ended. Closing the lid sleeps the Mac as usual.");
    }
    sync_lid_menu(st, false);
}

#[derive(Serialize)]
struct LidView {
    supported: bool,
    /// The power helper is installed: arming needs no password.
    helper: bool,
    armed: bool,
    armed_left: Option<u64>,
    pending_left: Option<u64>,
    skip_next: bool,
    action: &'static str,
    /// Arms itself at every launch (armed once with the helper in place).
    auto_arm: bool,
    log: Vec<String>,
}

fn lid_view(st: &AppState) -> LidView {
    let action = lid_action_name(&lock(&st.cfg).lid.action);
    let rt = lock(&st.lid);
    LidView {
        supported: lid::has_lid(),
        helper: tools::helper_installed(),
        armed: rt.armed,
        armed_left: rt.until.map(secs_until),
        pending_left: rt.pending.map(secs_until),
        skip_next: rt.skip_next,
        action,
        auto_arm: tools::helper_installed() && lid_auto_file(st).exists(),
        log: rt.log.iter().rev().cloned().collect(),
    }
}

/// Starts (or restarts) a session: `secs` of `None` runs until stopped.
fn awake_start(app: &AppHandle, secs: Option<u64>, by_trigger: bool) {
    let display = lock(&app.state::<AppState>().cfg).awake.display;
    awake_start_with(app, secs, by_trigger, display);
}

/// `display`: also keep the screen on. Background work (an agent, a download) lets it sleep.
fn awake_start_with(app: &AppHandle, secs: Option<u64>, by_trigger: bool, display: bool) {
    let st = app.state::<AppState>();
    let cfg = lock(&st.cfg).awake.clone();
    awake_kill(&st);
    *lock(&st.awake) = tools::keep_awake(display, secs).ok();
    let on = awake_on(&st);
    {
        let mut rt = lock(&st.awake_rt);
        if on && !rt.active {
            rt.sessions += 1;
            rt.started = Some(Instant::now());
        }
        rt.active = on;
        rt.by_trigger = on && by_trigger;
        rt.end = secs.filter(|_| on).map(|s| Instant::now() + Duration::from_secs(s));
        if !by_trigger {
            rt.blocked = false;
            rt.blocked_by_battery = false;
        }
    }
    if on {
        lock(&st.awake_rt).lid_refused = false;
        sync_nosleep(app);
    }
    if on && cfg.notify {
        alerts::notify("Keeping your Mac awake", &secs.map_or("Until you stop it.".to_string(), |s| format!("For {}.", span(s))));
    }
    sync_awake_menu(&st);
    st.wake();
}

/// Bookkeeping when a session is over, however it ended.
fn awake_finish(st: &AppState, why: &str) {
    let notify = lock(&st.cfg).awake.notify;
    {
        let mut rt = lock(&st.awake_rt);
        if !rt.active {
            return;
        }
        rt.active = false;
        rt.by_trigger = false;
        rt.end = None;
        if let Some(t) = rt.started.take() {
            rt.total_secs += t.elapsed().as_secs();
        }
    }
    if notify {
        alerts::notify("Awake session ended", why);
    }
    sync_awake_menu(st);
    st.wake();
}

/// Kills the session and books it as over. `block`: triggers stay quiet until their condition
/// clears (`Some(true)`: the battery limit did it, so the charger lifts it too).
fn awake_end(st: &AppState, why: &str, block: Option<bool>) {
    awake_kill(st);
    if let Some(by_battery) = block {
        let mut rt = lock(&st.awake_rt);
        rt.blocked = true;
        rt.blocked_by_battery = by_battery;
    }
    awake_finish(st, why);
}

fn awake_stop(app: &AppHandle) {
    let st = app.state::<AppState>();
    let by_trigger = lock(&st.awake_rt).by_trigger;
    awake_end(&st, "You stopped it.", by_trigger.then_some(false));
    sync_nosleep(app);
}

/// Menu bar cup, ⌥⌘A: starts a session (default length) or stops the running one.
pub fn awake_toggle(app: &AppHandle) {
    let on = awake_on(&app.state::<AppState>());
    awake_set(app, !on);
}

/// The plain on switch uses the default session length from the settings.
fn awake_set(app: &AppHandle, on: bool) {
    if on {
        let m = u64::from(lock(&app.state::<AppState>().cfg).awake.default_minutes);
        awake_start(app, (m > 0).then_some(m * 60), false);
    } else {
        awake_stop(app);
    }
}

fn agent_idle(a: &AwakeSettings) -> Duration {
    Duration::from_secs(u64::from(a.agent_idle_min) * 60)
}

/// The app and agent triggers from one process scan (no child processes), at most every 5 s.
/// Returns (an app from the list runs, an agent works, agents that just finished).
fn proc_triggers(st: &AppState, a: &AwakeSettings) -> (bool, bool, Vec<String>) {
    let idle = agent_idle(a);
    let mut rt = lock(&st.awake_rt);
    if !a.agents {
        rt.agents = agents::Agents::default();
    }
    let mut finished = vec![];
    if (a.agents || !a.apps.is_empty()) && rt.scan_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
        rt.scan_at = Some(Instant::now());
        let table = agents::scan();
        rt.apps_seen = agents::any_named(&table, &a.apps);
        if a.agents {
            finished = rt.agents.update(&table, &a.agent_names, idle);
        }
    }
    finished.dedup();
    (rt.apps_seen && !a.apps.is_empty(), a.agents && rt.agents.working(idle), finished)
}

fn join_names(v: &[String]) -> String {
    let mut v: Vec<String> = v.iter().map(|n| agents::label(n)).collect();
    v.dedup();
    match v.len() {
        0 => String::new(),
        1 => v.remove(0),
        _ => format!("{} and {}", v[..v.len() - 1].join(", "), v[v.len() - 1]),
    }
}

/// Once per sampler tick: sessions that ran out, the battery and heat limits and the triggers.
fn awake_tick(app: &AppHandle, st: &AppState, cfg: &Settings, snap: &stats::Snapshot, timer_on: bool) {
    let a = &cfg.awake;
    if lock(&st.awake_rt).active && !awake_on(st) {
        let timed_out = lock(&st.awake_rt).end.is_some_and(|e| Instant::now() + Duration::from_secs(2) >= e);
        awake_finish(st, "The time is up.");
        if timed_out && a.end_action != "none" {
            let _ = tools::power_now(&a.end_action);
        }
    }
    let batt = snap.battery.as_ref();
    if a.low_battery > 0 && awake_on(st) && batt.is_some_and(|b| !b.plugged && b.percent <= a.low_battery as f32) {
        awake_end(st, "The battery is low.", Some(true));
    }
    if a.max_temp_c > 0 && awake_on(st) && snap.cpu_temp.is_some_and(|t| t >= a.max_temp_c as f32) {
        awake_end(st, "The Mac got too hot.", Some(false));
    }
    let (apps_on, agents_on, finished) = proc_triggers(st, a);
    let net_on = a.net_kbps > 0 && {
        let mut rt = lock(&st.awake_rt);
        if snap.net_down + snap.net_up >= f64::from(a.net_kbps) * 1000.0 {
            rt.net_busy_at = Some(Instant::now());
        }
        // Held for a minute: a download pauses between files and chunks.
        rt.net_busy_at.is_some_and(|t| t.elapsed() < Duration::from_secs(60))
    };
    let working = {
        let rt = lock(&st.awake_rt);
        let mut names: Vec<String> = rt.agents.view(agent_idle(a)).into_iter().filter(|v| v.working).map(|v| v.name).collect();
        names.dedup();
        let verb = if names.len() > 1 { "are" } else { "is" };
        format!("{} {verb}", names.join(", "))
    };
    let ssid = snap.wifi.as_ref().and_then(|w| w.ssid.as_deref());
    // Every trigger with the reason the dashboard shows; the first true one names the session.
    let fg = [
        (a.timer && timer_on, "The timer runs".to_string()),
        (a.on_power && batt.is_some_and(|b| b.plugged), "On the power adapter".to_string()),
        (
            a.battery_above > 0 && batt.is_some_and(|b| b.percent >= a.battery_above as f32),
            format!("Battery at {}% or more", a.battery_above),
        ),
        (a.cpu_above > 0 && snap.cpu >= a.cpu_above as f32, format!("CPU at {}% or more", a.cpu_above)),
        (ssid.is_some_and(|s| a.wifi.iter().any(|n| n == s)), format!("On Wi-Fi {}", ssid.unwrap_or(""))),
        (apps_on, "An app from your list runs".to_string()),
        (a.external_display && lid::external_displays() > 0, "An external display is connected".to_string()),
    ];
    // Background work: the Mac must stay up, the screen may sleep.
    let bg = [(agents_on, format!("{working} working")), (net_on, "A download or upload is running".to_string())];
    let want = fg.iter().chain(&bg).any(|(on, _)| *on);
    let only_bg = !fg.iter().any(|(on, _)| *on);
    lock(&st.awake_rt).why = fg.iter().chain(&bg).find(|(on, _)| *on).map(|(_, w)| w.clone()).unwrap_or_default();
    let done = (!finished.is_empty()).then(|| format!("{} finished.", join_names(&finished)));
    let (blocked, by_trigger) = {
        let mut rt = lock(&st.awake_rt);
        // A manual stop holds until the triggers clear; the low-battery stop also ends on the charger.
        if !want || rt.blocked_by_battery && batt.is_some_and(|b| b.plugged) {
            rt.blocked = false;
            rt.blocked_by_battery = false;
        }
        (rt.blocked, rt.by_trigger)
    };
    let on = awake_on(st);
    if want && !on && !blocked {
        awake_start_with(app, None, true, a.display && !only_bg);
    } else if !want && on && by_trigger {
        match &done {
            Some(d) => {
                awake_end(st, &format!("{d} Your Mac can sleep again."), None);
                if a.agent_end_action != "none" {
                    let _ = tools::power_now(&a.agent_end_action);
                }
            }
            None => awake_end(st, "The trigger ended.", None),
        }
        return;
    }
    // The session goes on (another trigger, or one you started): still say the agent is done.
    if let Some(d) = done.filter(|_| a.notify) {
        let why = lock(&st.awake_rt).why.clone();
        let body = if awake_on(st) && !why.is_empty() { format!("Still awake: {why}.") } else { "Done.".to_string() };
        alerts::notify(&d, &body);
    }
}

// ------------------------------------------------------------------ sampler

/// Switches DNS back to the default while a captive portal is up, and restores it afterwards.
/// Both steps ask for the administrator password, which is why the option is off by default.
fn dns_revert(st: &AppState, prev: &str, now: &str) {
    let apply = |label: String| {
        thread::spawn(move || {
            let _ = match label.strip_prefix("custom:") {
                Some(servers) => dns::set_custom(servers),
                None => dns::set(&label),
            };
        });
    };
    if prev != "portal" && now == "portal" {
        if let Some(applied) = lock(&st.dns_applied).clone().filter(|p| p != "default") {
            *lock(&st.dns_restore) = Some(applied);
            apply("default".into());
        }
    } else if prev == "portal" && now == "ok" {
        if let Some(restore) = lock(&st.dns_restore).take() {
            apply(restore);
        }
    }
}

fn spawn_sampler(app: AppHandle) {
    let a = app.clone();
    let handle = thread::Builder::new()
        .name("bw-sampler".into())
        .stack_size(1 << 20)
        .spawn(move || {
            let st = a.state::<AppState>();
            let mut sampler = stats::Sampler::new(&st.data_dir.join("usage.json"));
            let debug = std::env::var_os("BARWATCH_DEBUG").is_some();
            let (mut n, mut prev_captive, mut trimmed, mut watched) = (0u32, String::new(), Instant::now(), Instant::now());
            loop {
                n += 1;
                if debug && n % 5 == 3 {
                    eprintln!("barwatch status items:\n{}", bar::debug_rects(&lock(&st.bar)));
                }
                let cfg = lock(&st.cfg).clone();
                let ui = st.ui_open.load(Relaxed) > 0;
                let timer = timer_left(&st);
                let mut on_battery = false;
                lid_tick(&a, &st);
                if cfg.paused {
                    let a2 = a.clone();
                    let _ = a.run_on_main_thread(move || bar::mark_paused(&mut lock(&a2.state::<AppState>().bar)));
                } else {
                    let has = |m: &str| cfg.bar.iter().any(|b| b == m);
                    let aw = &cfg.awake;
                    let want = stats::Want {
                        gpu: has("gpu"),
                        battery: has("batt") || aw.low_battery > 0 || aw.on_power || aw.battery_above > 0 || cfg.battery_interval_s > 0,
                        // The "running hot" alert too: without it the alert never saw a temperature.
                        temps: has("temp") || aw.max_temp_c > 0 || cfg.alerts.enabled && cfg.alerts.temp_c > 0,
                        // The Wi-Fi module itself, or the network trigger (which needs the name).
                        wifi: has("wifi") || !aw.wifi.is_empty(),
                        detail: ui,
                        net_apps: cfg.net_apps,
                        sensors: has("power") || has("fan"),
                        disk: has("disk") || cfg.alerts.enabled && cfg.alerts.disk_free_pct > 0,
                    };
                    // Drains whatever the system frameworks autorelease on this run-loop-less thread.
                    let snap = objc2::rc::autoreleasepool(|_| sampler.tick(&want));
                    *lock(&st.snap) = snap.clone();
                    on_battery = snap.battery.as_ref().is_some_and(|b| !b.plugged);
                    let view = lock(&st.ping).view();
                    awake_tick(&a, &st, &cfg, &snap, timer.is_some());
                    sync_awake_text(&st);
                    sync_nosleep(&a);

                    let now = history::unix_now();
                    let event = {
                        let mut o = lock(&st.outages);
                        let e = o.observe(now, &view);
                        if e.is_some() {
                            let _ = o.save(&st.data_dir.join("outages.json"));
                        }
                        e
                    };
                    if cfg.alerts.enabled {
                        for al in lock(&st.alerts).evaluate(now, &cfg.alerts, &snap, &view, event.as_ref()) {
                            alerts::notify(&al.title, &al.body);
                        }
                    }
                    if cfg.dns_auto_revert {
                        dns_revert(&st, &prev_captive, &view.captive.state);
                    }
                    prev_captive.clone_from(&view.captive.state);
                    let awake = awake_on(&st).then(|| awake_left(&st));
                    let ctx = bar::Ctx { timer, hide_open: hide::mode() != hide::Mode::Hidden, clock: bar::clock(&cfg), awake };
                    refresh(&a, &st, &cfg, snap, view, ctx);
                }
                if watched.elapsed() >= Duration::from_secs(20) {
                    watched = Instant::now();
                    watch_icons(&a);
                }
                // Long-running processes slowly collect freed-but-kept heap pages; hand them back.
                if trimmed.elapsed() >= Duration::from_secs(300) {
                    trimmed = Instant::now();
                    trim_heap();
                }
                match st.trim_in.load(Relaxed) {
                    0 => {}
                    1 => {
                        st.trim_in.store(0, Relaxed);
                        trim_heap();
                    }
                    k => st.trim_in.store(k - 1, Relaxed),
                }
                let every = if on_battery { cfg.bar_interval_s.max(cfg.battery_interval_s) } else { cfg.bar_interval_s };
                let countdown = lock(&st.lid).pending.is_some();
                thread::park_timeout(Duration::from_secs(if ui || countdown || timer.is_some() { 1 } else { u64::from(every) }));
            }
        })
        .expect("spawn sampler");
    let _ = app.state::<AppState>().sampler.set(handle.thread().clone());
}

/// Something an update restart would cut short.
fn update_busy(st: &AppState) -> bool {
    awake_on(st) || timer_left(st).is_some() || st.ui_open.load(Relaxed) > 0 || lock(&st.lid).pending.is_some()
}

/// Downloads and installs the latest release over this app, then restarts into it.
async fn update_now(app: &AppHandle) -> Result<Option<String>, String> {
    let bundle = tools::own_bundle().ok_or("Top Frame is not running from an app bundle")?;
    let b2 = bundle.clone();
    let installed = blocking(move || tools::update_bundle(&b2, env!("CARGO_PKG_VERSION"))).await??;
    if let Some(tag) = &installed {
        alerts::notify("Top Frame updated", &format!("Restarting with {tag}."));
        tools::relaunch_after_exit(&bundle);
        app.exit(0);
    }
    Ok(installed)
}

/// Automatic updates: first look 2 minutes after launch, then every 6 hours. A found update
/// waits (re-checked hourly) while Top Frame is busy, so nothing running is cut short. The armed
/// lid action and all settings survive the restart.
fn spawn_updater(app: &AppHandle) {
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(120)).await;
        let mut told = String::new();
        loop {
            let st = a.state::<AppState>();
            let mut wait = 6 * 3600;
            if lock(&st.cfg).update_check && tools::own_bundle().is_some() {
                if update_busy(&st) {
                    wait = 3600;
                } else if let Err(e) = update_now(&a).await {
                    // Say it once per problem, not every few hours.
                    if e != told {
                        alerts::notify("Top Frame could not update itself", &e);
                        told = e;
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    });
}

// ------------------------------------------------------------------ native menu

fn build_menu(app: &AppHandle, cfg: &Settings) -> tauri::Result<MenuParts> {
    let row = |text: &str| MenuItem::with_id(app, "open", text, true, None::<&str>);
    let head = MenuItem::with_id(app, "head", concat!("Top Frame ", env!("CARGO_PKG_VERSION")), false, None::<&str>)?;
    let rows = ["CPU", "Memory", "Disk", "Network", "Battery", "Avoided", "Ping"]
        .into_iter()
        .map(|t| row(t).map(|r| (r, String::new())))
        .collect::<tauri::Result<Vec<_>>>()?;
    let open = MenuItem::with_id(app, "open", "Open Dashboard", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, Some("CmdOrCtrl+,"))?;
    let pause = CheckMenuItem::with_id(app, "pause", "Pause monitoring", true, cfg.paused, None::<&str>)?;
    let numbers = CheckMenuItem::with_id(app, "numbers", "Numbers only (no graphs)", true, cfg.bar_text_only, None::<&str>)?;
    let awake = CheckMenuItem::with_id(app, "awake", "Keep Mac awake", true, false, None::<&str>)?;
    let awake_for = Submenu::with_items(
        app,
        "Keep awake for",
        true,
        &[
            &MenuItem::with_id(app, "awake_15", "15 minutes", true, None::<&str>)?,
            &MenuItem::with_id(app, "awake_30", "30 minutes", true, None::<&str>)?,
            &MenuItem::with_id(app, "awake_60", "1 hour", true, None::<&str>)?,
            &MenuItem::with_id(app, "awake_120", "2 hours", true, None::<&str>)?,
            &MenuItem::with_id(app, "awake_240", "4 hours", true, None::<&str>)?,
            &MenuItem::with_id(app, "awake_480", "8 hours", true, None::<&str>)?,
        ],
    )?;
    let awake_lid = CheckMenuItem::with_id(app, "awake_lid", "Keep awake with lid closed", true, cfg.awake.lid, None::<&str>)?;
    let lid_armed = CheckMenuItem::with_id(app, "lid_arm", "Armed", true, false, None::<&str>)?;
    let lid_skip = CheckMenuItem::with_id(app, "lid_skip", "Skip next lid close", true, false, None::<&str>)?;
    let lid_cancel = MenuItem::with_id(app, "lid_cancel", "Cancel pending action", false, None::<&str>)?;
    let lid_menu = Submenu::with_items(
        app,
        "Lid Action",
        true,
        &[
            &lid_armed,
            &MenuItem::with_id(app, "lid_arm_60", "Arm for 1 hour", true, None::<&str>)?,
            &MenuItem::with_id(app, "lid_arm_240", "Arm for 4 hours", true, None::<&str>)?,
            &MenuItem::with_id(app, "lid_arm_480", "Arm for 8 hours", true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &lid_skip,
            &lid_cancel,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "lid_preview", "Preview countdown", true, None::<&str>)?,
            &MenuItem::with_id(app, "lid_test", "Test lid for 30 s (dry run)", true, None::<&str>)?,
            &MenuItem::with_id(app, "lid_report", "Copy diagnostic report", true, None::<&str>)?,
            &MenuItem::with_id(app, "lid_settings", "Lid Action Settings…", true, None::<&str>)?,
        ],
    )?;
    let timer = Submenu::with_items(
        app,
        "Timer",
        true,
        &[
            &MenuItem::with_id(app, "timer5", "5 minutes", true, None::<&str>)?,
            &MenuItem::with_id(app, "timer10", "10 minutes", true, None::<&str>)?,
            &MenuItem::with_id(app, "timer25", "25 minutes", true, None::<&str>)?,
            &MenuItem::with_id(app, "timer_stop", "Stop timer", true, None::<&str>)?,
        ],
    )?;
    let hide_items = if hide::supported() {
        Some((
            CheckMenuItem::with_id(app, "hide", "Hide menu bar icons    ⌥⌘,", true, hide::mode() == hide::Mode::Hidden, None::<&str>)?,
            MenuItem::with_id(app, "reveal_all", "Reveal all icons    ⌃⌥⌘,", true, None::<&str>)?,
        ))
    } else {
        None
    };
    let quit = MenuItem::with_id(app, "quit", "Quit Top Frame", true, Some("CmdOrCtrl+Q"))?;
    let (s1, s2, s3) = (PredefinedMenuItem::separator(app)?, PredefinedMenuItem::separator(app)?, PredefinedMenuItem::separator(app)?);

    let mut items: Vec<&dyn IsMenuItem<Wry>> = vec![&head, &s1];
    items.extend(rows.iter().map(|(r, _)| r as &dyn IsMenuItem<Wry>));
    items.extend([&s2 as &dyn IsMenuItem<Wry>, &open, &settings, &numbers]);
    if let Some((h, r)) = &hide_items {
        items.extend([h as &dyn IsMenuItem<Wry>, r]);
    }
    items.extend([&awake as &dyn IsMenuItem<Wry>, &awake_for, &awake_lid, &lid_menu, &timer, &pause, &s3, &quit]);
    let menu = Menu::with_items(app, &items)?;
    Ok(MenuParts {
        menu,
        rows: Mutex::new(rows),
        pause,
        numbers,
        hide: hide_items.map(|(h, _)| h),
        awake,
        awake_text: Mutex::default(),
        awake_lid,
        lid_menu,
        lid_armed,
        lid_skip,
        lid_cancel,
        lid_shown: Mutex::default(),
    })
}

fn set_paused(app: &AppHandle, paused: bool) {
    let st = app.state::<AppState>();
    update_cfg(&st, |c| c.paused = paused);
    if let Some(m) = st.menu.get() {
        let _ = m.pause.set_checked(paused);
    }
    st.wake();
}

/// Menu: a failed arm says why.
fn lid_arm_menu(app: &AppHandle, secs: Option<u64>) {
    if let Err(e) = lid_arm(app, secs) {
        alerts::notify("Lid action", &format!("Not armed: {e}."));
    }
}

fn on_menu(app: &AppHandle, id: &str) {
    let st = app.state::<AppState>();
    match id {
        "open" => ui::open(app, "popover", None),
        "settings" => ui::open(app, "settings", None),
        "pause" => {
            // Read first: a guard in the call's arguments would still be held when set_paused locks.
            let on = !lock(&st.cfg).paused;
            set_paused(app, on);
        }
        "numbers" => {
            let on = update_cfg(&st, |c| {
                c.bar_text_only = !c.bar_text_only;
                c.bar_text_only
            });
            if let Some(m) = st.menu.get() {
                let _ = m.numbers.set_checked(on);
            }
            st.wake();
        }
        "hide" => hide_toggle(app),
        "reveal_all" => hide_reveal_all(app),
        "awake" => awake_toggle(app),
        "awake_lid" => awake_lid_toggle(app),
        "lid_arm" => {
            if lock(&st.lid).armed {
                lid_disarm(app, "from the menu");
            } else {
                lid_arm_menu(app, None);
            }
        }
        id if id.starts_with("lid_arm_") => {
            if let Ok(m) = id[8..].parse::<u64>() {
                lid_arm_menu(app, Some(m * 60));
            }
        }
        "lid_skip" => {
            let on = !lock(&st.lid).skip_next;
            lid_skip(app, on);
        }
        "lid_cancel" => lid_cancel(app),
        "lid_preview" => {
            let cfg = lock(&st.cfg).lid.clone();
            lid_countdown(app, &cfg, true);
        }
        "lid_test" => {
            if let Err(e) = lid_test(app, 30) {
                alerts::notify("Lid test", &e);
            } else {
                alerts::notify("Lid test", "For 30 s, closing and opening the lid is logged; nothing runs.");
            }
        }
        "lid_report" => {
            let report = lid_report(&st);
            if tools::copy_text(&report) {
                alerts::notify("Lid report copied", "Paste it into a bug report.");
            }
        }
        "lid_settings" => ui::open_section(app, "lid"),
        id if id.starts_with("awake_") => {
            if let Ok(m) = id[6..].parse::<u64>() {
                awake_start(app, (m > 0).then_some(m * 60), false);
            }
        }
        "timer_stop" => timer_stop(&st),
        id if id.starts_with("timer") => {
            if let Ok(m) = id[5..].parse::<u64>() {
                timer_start(app, m * 60);
            }
        }
        "quit" => app.exit(0),
        _ => {}
    }
}

fn rebuild_bar(app: &AppHandle) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let st = a.state::<AppState>();
        let cfg = lock(&st.cfg).clone();
        // Items created while icons are hidden are never placed by macOS (Top Frame's own
        // included): lift the hiding, rebuild, and hide again once they are on the bar.
        let mode = hide::mode();
        if hide::is_active() {
            hide::deactivate();
        }
        if let Some(m) = st.menu.get() {
            if let Err(e) = bar::rebuild(&a, &mut lock(&st.bar), &cfg, &m.menu) {
                eprintln!("barwatch: menu bar items: {e}");
            }
        }
        if mode != hide::Mode::All {
            hide_after_placed(&a, mode);
        }
        st.wake();
    });
}

/// Hides (or reveals) once macOS has placed the status items: an assertion made before that
/// swallows Top Frame's own icons for good, so the app looks like it never started.
fn hide_after_placed(app: &AppHandle, mode: hide::Mode) {
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        // shortcut: fixed wait for macOS to place new items (well under a second here); poll the item frames if 2 s ever proves short.
        tokio::time::sleep(Duration::from_secs(2)).await;
        if hide::mode() == hide::Mode::All {
            hide_post(&a, mode);
        }
    });
}

/// Puts Top Frame's icons back if macOS dropped them while icons are hidden (after sleep, a
/// display change or a menu bar restart): seen twice in a row, rebuild once, at most every 10 min.
fn watch_icons(app: &AppHandle) {
    static STRIKES: AtomicU64 = AtomicU64::new(0);
    static LAST_FIX: AtomicU64 = AtomicU64::new(0);
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let st = a.state::<AppState>();
        if !hide::is_active() || !bar::unplaced(&lock(&st.bar)) {
            STRIKES.store(0, Relaxed);
            return;
        }
        let now = history::unix_now();
        if STRIKES.fetch_add(1, Relaxed) >= 1 && now.saturating_sub(LAST_FIX.load(Relaxed)) >= 600 {
            STRIKES.store(0, Relaxed);
            LAST_FIX.store(now, Relaxed);
            debug("menu bar items were not placed: rebuilding them");
            rebuild_bar(&a);
        }
    });
}

// ------------------------------------------------------------------ hide (Dimble)

/// Switches the menu bar to `mode`. Main thread only.
fn do_hide(app: &AppHandle, mode: hide::Mode, cfg: &HideSettings) -> Result<(), String> {
    let result = hide::apply(cfg, mode);
    let st = app.state::<AppState>();
    if let Some(item) = st.menu.get().and_then(|m| m.hide.as_ref()) {
        let _ = item.set_checked(hide::mode() == hide::Mode::Hidden);
    }
    st.wake();
    result
}

/// Fire-and-forget version for menu, hotkey, mouse and timer callers.
fn hide_post(app: &AppHandle, mode: hide::Mode) {
    let cfg = lock(&app.state::<AppState>().cfg).hide.clone();
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Err(e) = do_hide(&a, mode, &cfg) {
            eprintln!("barwatch: hide: {e}");
        }
    });
}

/// After a reveal, hide again once the configured delay passes (unless overtaken).
fn schedule_rehide(app: &AppHandle, gen: u64, secs: u32) {
    if secs == 0 {
        return;
    }
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(secs as u64)).await;
        if a.state::<AppState>().hide_gen.load(Relaxed) == gen {
            hide_post(&a, hide::Mode::Hidden);
        }
    });
}

/// Goes to `mode`; anything but `Hidden` hides again after the configured delay.
pub fn hide_to(app: &AppHandle, mode: hide::Mode) {
    if !hide::supported() {
        return;
    }
    let st = app.state::<AppState>();
    let secs = lock(&st.cfg).hide.auto_rehide_s;
    let gen = st.hide_gen.fetch_add(1, Relaxed) + 1;
    hide_post(app, mode);
    if mode != hide::Mode::Hidden {
        schedule_rehide(app, gen, secs);
    }
}

/// Tells the user how to get the icons back, because Top Frame's own icons may be hidden too.
/// Once a minute at most; never for the automatic hide after a reveal.
fn announce_hidden() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = history::unix_now();
    if now.saturating_sub(LAST.swap(now, Relaxed)) >= 60 {
        alerts::notify("Menu bar icons hidden", "Press ⌥⌘, or run `barwatch reveal` to bring them back.");
    }
}

/// Chevron click, menu item and ⌥⌘,: reveal when hidden, hide when revealed. The first use also
/// switches the feature on.
pub fn hide_toggle(app: &AppHandle) {
    if !hide::supported() {
        return;
    }
    if !lock(&app.state::<AppState>().cfg).hide.enabled {
        hide_enable(app);
        announce_hidden();
        return;
    }
    let to = if hide::mode() == hide::Mode::Hidden { hide::Mode::Revealed } else { hide::Mode::Hidden };
    if to == hide::Mode::Hidden {
        announce_hidden();
    }
    hide_to(app, to);
}

/// First use of hiding: saves it as on, adds the chevron, starts the mouse monitor (click away,
/// hover, middle click), and hides once macOS has placed the new items.
fn hide_enable(app: &AppHandle) {
    let st = app.state::<AppState>();
    let cfg = update_cfg(&st, |c| {
        c.hide.enabled = true;
        c.hide.clone()
    });
    st.hide_gen.fetch_add(1, Relaxed);
    rebuild_bar(app);
    let a = app.clone();
    let _ = app.run_on_main_thread(move || sync_mouse(&a, &cfg));
    hide_after_placed(app, hide::Mode::Hidden);
}

const NOTHING_HIDDEN: &str = "Hiding is off, so no icon is hidden.";

/// Double-click on the chevron, ⌃⌥⌘, and the menu.
pub fn hide_reveal_all(app: &AppHandle) {
    if lock(&app.state::<AppState>().cfg).hide.enabled {
        hide_to(app, hide::Mode::All);
    } else {
        alerts::notify(
            "Nothing to reveal",
            "Hiding is off. Icons missing anyway are hidden by macOS (System Settings › Menu Bar) or do not fit next to the notch.",
        );
    }
}

fn on_mouse(app: &AppHandle, ev: mouse::Event) {
    let st = app.state::<AppState>();
    let cfg = lock(&st.cfg).hide.clone();
    match ev {
        mouse::Event::Entered if cfg.hover && hide::mode() == hide::Mode::Hidden => {
            let gen = st.hover_gen.fetch_add(1, Relaxed) + 1;
            let a = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(cfg.hover_delay_ms as u64)).await;
                if a.state::<AppState>().hover_gen.load(Relaxed) == gen && hide::mode() == hide::Mode::Hidden {
                    hide_to(&a, hide::Mode::Revealed);
                }
            });
        }
        mouse::Event::Left => {
            st.hover_gen.fetch_add(1, Relaxed);
        }
        mouse::Event::ClickAway(x, y) if cfg.click_away && hide::mode() != hide::Mode::Hidden => {
            if mouse::plain_click((x, y), &mouse::windows()) {
                hide_to(app, hide::Mode::Hidden);
            }
        }
        mouse::Event::MiddleClick if cfg.middle_click => hide_toggle(app),
        mouse::Event::BarClick(x, y) if cfg.empty_click => {
            let a = app.clone();
            // App menus open on click: look a moment later, so a click that opened one is not "empty".
            let _ = thread::Builder::new().name("bw-barclick".into()).stack_size(256 << 10).spawn(move || {
                thread::sleep(Duration::from_millis(220));
                if mouse::empty_space((x, y), &mouse::windows()) {
                    hide_toggle(&a);
                }
            });
        }
        _ => {}
    }
}

/// Installs or removes the global mouse monitor to match the settings. Main thread only.
fn sync_mouse(app: &AppHandle, cfg: &HideSettings) {
    if hide::supported() && cfg.enabled && (cfg.hover || cfg.click_away || cfg.middle_click || cfg.empty_click) {
        let a = app.clone();
        let ok = mouse::install(cfg.hover, move |ev| on_mouse(&a, ev));
        debug(&format!("mouse monitor installed: {ok}"));
    } else {
        mouse::uninstall();
    }
}

/// Runs `f` on the main thread and waits for the result. Never call from the main thread.
async fn on_main<T: Send + 'static>(app: &AppHandle, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(f());
    })
    .ok()?;
    tokio::time::timeout(Duration::from_secs(5), rx).await.ok()?.ok()
}

// ------------------------------------------------------------------ commands (UI process, CLI -> here)

#[derive(Serialize)]
struct Dash {
    snap: Arc<stats::Snapshot>,
    ping: ping::View,
    paused: bool,
    version: &'static str,
    awake: bool,
    /// Seconds left of a timed session.
    awake_left: Option<u64>,
    /// Started by a trigger rather than by hand.
    awake_trigger: bool,
    /// The trigger that keeps it running, in words.
    awake_why: String,
    /// AI coding agents running now, and which of them work.
    agents: Vec<agents::AgentView>,
    /// (sessions, seconds awake in total) since Top Frame started.
    awake_stats: (u32, u64),
    timer: Option<(u64, u64)>,
    outages: Vec<history::Outage>,
    hide: hide::Mode,
    lid: LidView,
}

/// `BARWATCH_DEBUG=1` logs UI calls, which is how a headless run proves the web view loaded.
fn debug(msg: &str) {
    if std::env::var_os("BARWATCH_DEBUG").is_some() {
        eprintln!("barwatch ui: {msg}");
    }
}

fn restart_ping(st: &AppState, cfg: &Settings) {
    let mut tasks = lock(&st.tasks);
    tasks.drain(..).for_each(|t| t.abort());
    *tasks = ping::start(&st.ping, cfg);
}

fn apply_settings(app: &AppHandle, st: &AppState, settings: Settings) -> Result<Settings, String> {
    let mut new = settings;
    new.sanitize();
    // Arming is runtime state: a settings page opened earlier must not overwrite it.
    new.lid.armed = lock(&st.cfg).lid.armed;
    // The lid-closed keep-awake options only switch on through `awake_lid_set` (it installs the helper).
    if !tools::helper_installed() {
        let c = lock(&st.cfg);
        new.awake.lid &= c.awake.lid;
        new.awake.agent_lid &= c.awake.agent_lid;
    }
    new.save(&st.cfg_path).map_err(|e| e.to_string())?;
    let old = std::mem::replace(&mut *lock(&st.cfg), Arc::new(new.clone()));
    let ping_changed = old.ping_hosts != new.ping_hosts
        || old.ping_interval_s != new.ping_interval_s
        || old.loss_window != new.loss_window
        || old.loss_mode != new.loss_mode
        || old.active_interval_s != new.active_interval_s
        || old.active_burst != new.active_burst
        || old.dns_probe != new.dns_probe
        || old.captive_check != new.captive_check
        || old.public_ip != new.public_ip;
    if ping_changed {
        restart_ping(st, &new);
    }
    if old.bar != new.bar || old.bar_mode != new.bar_mode || old.hide.enabled != new.hide.enabled || old.hide.chevron != new.hide.chevron {
        rebuild_bar(app);
    }
    if old.hide != new.hide && hide::supported() {
        let (cfg, was_enabled) = (new.hide.clone(), old.hide.enabled);
        let a = app.clone();
        let _ = app.run_on_main_thread(move || {
            if cfg.enabled && !was_enabled {
                // The chevron is being added: hide once macOS has placed it.
                hide_after_placed(&a, hide::Mode::Hidden);
            } else if !cfg.enabled || hide::mode() != hide::Mode::All {
                // Re-applying while hidden picks up allow-list changes.
                let _ = do_hide(&a, if cfg.enabled { hide::mode() } else { hide::Mode::All }, &cfg);
            }
            sync_mouse(&a, &cfg);
        });
    }
    if old.awake.wifi.is_empty() && !new.awake.wifi.is_empty() {
        let a = app.clone();
        thread::spawn(move || {
            if wifi::location::status() == "ask" {
                let _ = a.run_on_main_thread(wifi::location::request);
            }
        });
    }
    #[cfg(target_os = "macos")]
    if old.dock_icon != new.dock_icon {
        let _ = app.set_dock_visibility(new.dock_icon);
        if new.dock_icon {
            let _ = app.run_on_main_thread(crate::dock::watch);
        }
    }
    if let Some(m) = st.menu.get() {
        let _ = m.pause.set_checked(new.paused);
        let _ = m.numbers.set_checked(new.bar_text_only);
        let _ = m.awake_lid.set_checked(new.awake.lid);
    }
    sync_lid_menu(st, false);
    sync_nosleep(app);
    st.wake();
    Ok(new)
}

fn to_json<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).ok_or_else(|| format!("missing argument `{key}`"))
}

fn bool_arg(args: &Value, key: &str) -> Result<bool, String> {
    args.get(key).and_then(Value::as_bool).ok_or_else(|| format!("missing argument `{key}`"))
}

/// `status`, not `spawn`: `open` returns at once, and a child nobody waits for stays a zombie.
fn open_with_system(arg: &str) -> Result<Value, String> {
    std::process::Command::new("/usr/bin/open").arg(arg).status().map(|_| Value::Null).map_err(|e| e.to_string())
}

fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> impl std::future::Future<Output = Result<T, String>> {
    let h = tauri::async_runtime::spawn_blocking(f);
    async move { h.await.map_err(|e| e.to_string()) }
}

/// Runs the charge limit tool off the async workers.
async fn charge_json(args: &[&str]) -> Result<Value, String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    to_json(blocking(move || charge::run(&args.iter().map(String::as_str).collect::<Vec<_>>())).await??)
}

fn parse_mode(s: &str) -> Result<hide::Mode, String> {
    match s {
        "hidden" => Ok(hide::Mode::Hidden),
        "revealed" => Ok(hide::Mode::Revealed),
        "all" => Ok(hide::Mode::All),
        other => Err(format!("unknown mode `{other}`")),
    }
}

fn diagnostics(st: &AppState) -> String {
    let (s, cfg) = (lock(&st.snap).clone(), lock(&st.cfg).clone());
    let v = lock(&st.ping).view();
    let b = s.battery.as_ref().map_or("no battery".to_string(), |b| format!("{:.0}%, {} cycles", b.percent, b.cycles.unwrap_or(0)));
    let net = v.targets.iter().map(|t| format!("{} avg {} loss {:.0}%", t.host, fmt::ms(t.avg), t.loss)).collect::<Vec<_>>().join("; ");
    format!(
        "Top Frame {}\n{} on {}\nCPU {:.0}% (user {:.0} / system {:.0}), {} P + {} E cores\nMemory {} of {} (app {}, wired {}, compressed {}), swap {}\nDisk {} of {}\nBattery {}\nNetwork ↓ {}/s ↑ {}/s, {}\nHide icons: {} (supported: {})\nMenu bar: {}",
        env!("CARGO_PKG_VERSION"),
        s.os,
        s.host,
        s.cpu,
        s.cpu_user,
        s.cpu_system,
        s.pcores,
        s.ecores,
        fmt::gb(s.mem_used),
        fmt::gb(s.mem_total),
        fmt::gb(s.mem_app),
        fmt::gb(s.mem_wired),
        fmt::gb(s.mem_compressed),
        fmt::gb(s.swap_used),
        fmt::gb(s.disk_used),
        fmt::gb(s.disk_total),
        b,
        fmt::rate(s.net_down),
        fmt::rate(s.net_up),
        if net.is_empty() { "no ping data".to_string() } else { net },
        if cfg.hide.enabled { "on" } else { "off" },
        hide::supported(),
        cfg.bar.join(", "),
    )
}

/// `defaults` keys macOS reads for the gap between status items.
fn icon_spacing(px: Option<u32>) -> Result<Value, String> {
    let run = |args: &[&str]| std::process::Command::new("/usr/bin/defaults").args(args).status().map(|s| s.success()).unwrap_or(false);
    let ok = match px {
        Some(n) => {
            let n = n.min(24).to_string();
            run(&["-currentHost", "write", "-globalDomain", "NSStatusItemSpacing", "-int", &n])
                && run(&["-currentHost", "write", "-globalDomain", "NSStatusItemSelectionPadding", "-int", &n])
        }
        None => {
            let a = run(&["-currentHost", "delete", "-globalDomain", "NSStatusItemSpacing"]);
            let b = run(&["-currentHost", "delete", "-globalDomain", "NSStatusItemSelectionPadding"]);
            a || b
        }
    };
    if ok {
        to_json("Saved. Log out and back in (or restart your menu bar apps) to apply.")
    } else {
        Err("could not change the icon spacing".into())
    }
}

/// Command line and `barwatch://` URL actions.
async fn cli_action(app: &AppHandle, action: &str, arg: &str) -> Result<Value, String> {
    let st = app.state::<AppState>();
    match action {
        "toggle" => hide_toggle(app),
        "hide" => {
            announce_hidden();
            hide_to(app, hide::Mode::Hidden)
        }
        "reveal" | "show" => hide_to(app, hide::Mode::Revealed),
        "reveal-all" | "show-all" => hide_to(app, hide::Mode::All),
        "open" | "dashboard" => ui::open(app, "popover", None),
        "settings" => ui::open(app, "settings", None),
        "pause" | "resume" => set_paused(app, action == "pause"),
        "awake" => match arg {
            "off" => awake_set(app, false),
            "toggle" => awake_toggle(app),
            a => match a.parse::<u64>() {
                Ok(m) if (1..=1440).contains(&m) => awake_start(app, Some(m * 60), false),
                _ => awake_set(app, true),
            },
        },
        "timer" => match arg.parse::<u64>() {
            Ok(min) if (1..=1440).contains(&min) => timer_start(app, min * 60),
            _ => timer_stop(&st),
        },
        "quit" => app.exit(0),
        "lid" => match arg {
            "off" => lid_disarm(app, "from the command line"),
            "skip" => lid_skip(app, true),
            "cancel" => lid_cancel(app),
            "status" => {}
            "report" => return to_json(lid_report(&st)),
            "preview" => {
                let cfg = lock(&st.cfg).lid.clone();
                lid_countdown(app, &cfg, true);
            }
            t if t == "test" || t.starts_with("test ") => {
                let secs = t[4..].trim().parse::<u64>().unwrap_or(20);
                if !(1..=300).contains(&secs) {
                    return Err("use: barwatch lid test [1-300 seconds]".into());
                }
                lid_test(app, secs)?;
            }
            "on" | "" => lid_arm(app, None)?,
            a => match a.parse::<u64>() {
                Ok(m) if (1..=10_080).contains(&m) => lid_arm(app, Some(m * 60))?,
                _ => return Err("use: barwatch lid on|off|<minutes>|skip|cancel|status|test [s]|preview|report".into()),
            },
        },
        "update" => {
            return to_json(match update_now(app).await? {
                Some(tag) => format!("updated to {tag}, restarting"),
                None => format!("up to date ({})", env!("CARGO_PKG_VERSION")),
            })
        }
        "charge" => {
            return match arg {
                "" | "status" => charge_json(&["get"]).await,
                "full" => charge_json(&["full"]).await,
                "off" => charge_json(&["set", "100"]).await,
                p if p.parse::<u8>().is_ok_and(|p| (50..=100).contains(&p)) => charge_json(&["set", p]).await,
                _ => Err("use: barwatch charge <80-100>|off|full|status".into()),
            };
        }
        "status" => {}
        // Dimble's Get / Set Menu Bar Layout: the sections as JSON, from text or a file.
        "layout" => {
            if arg.is_empty() || arg == "get" {
                let h = lock(&st.cfg).hide.clone();
                return to_json(json!({ "visible": h.visible, "always_hidden": h.always_hidden }));
            }
            let text = arg.strip_prefix("set ").unwrap_or(arg).trim();
            let text =
                if text.starts_with('{') { text.to_string() } else { std::fs::read_to_string(text).map_err(|e| format!("{text}: {e}"))? };
            let v: Value = serde_json::from_str(&text).map_err(|e| format!("not a layout: {e}"))?;
            let list = |k: &str| -> Vec<String> {
                v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
            };
            let mut new = (**lock(&st.cfg)).clone();
            (new.hide.visible, new.hide.always_hidden) = (list("visible"), list("always_hidden"));
            apply_settings(app, &st, new)?;
        }
        // `move <app name or bundle id> visible|hidden|always-hidden`, like `dimble://move`.
        "move" => {
            let (who, to) = arg.rsplit_once(' ').ok_or("use: barwatch move <app> visible|hidden|always-hidden")?;
            let apps = on_main(app, || hide::running_apps(false)).await.unwrap_or_default();
            let w = who.to_lowercase();
            let bundle = apps
                .iter()
                .find(|a| a.id.to_lowercase() == w || a.name.to_lowercase() == w)
                .map(|a| a.id.clone())
                .or_else(|| (who.contains('.') && crate::settings::valid_module(&format!("app:{who}"))).then(|| who.to_string()))
                .ok_or_else(|| format!("no running app called {who}"))?;
            let mut new = (**lock(&st.cfg)).clone();
            new.hide.visible.retain(|b| *b != bundle);
            new.hide.always_hidden.retain(|b| *b != bundle);
            match to {
                "visible" => new.hide.visible.push(bundle),
                "always-hidden" | "always_hidden" => new.hide.always_hidden.push(bundle),
                "hidden" => {}
                _ => return Err("the section is visible, hidden or always-hidden".into()),
            }
            apply_settings(app, &st, new)?;
        }
        other => return Err(format!("unknown action `{other}`")),
    }
    to_json(json!({
        "hide": hide::mode(),
        "hide_supported": hide::supported(),
        "paused": lock(&st.cfg).paused,
        "awake": awake_on(&st),
        "awake_left": awake_left(&st),
        "lid": lid_view(&st),
        "timer_left": timer_left(&st).map(|t| t.0),
    }))
}

/// A pid `proc_quit` may signal: in `i32` range (a wrapped 4294967295 is -1, which signals every
/// process of this user), not launchd and not Top Frame itself.
fn quit_target(pid: i64) -> Option<i32> {
    i32::try_from(pid).ok().filter(|p| *p > 1 && i64::from(*p) != i64::from(std::process::id()))
}

/// `barwatch://` links can be opened by any web page or app. They must not arm the lid action
/// (it powers the Mac off on lid close) or change the battery charge limit; disarming, skipping
/// and cancelling stay allowed.
fn url_allowed(action: &str, arg: &str) -> bool {
    match action {
        "charge" => false,
        "lid" => matches!(arg, "off" | "skip" | "cancel"),
        _ => true,
    }
}

/// Every request from the UI process and the command line lands here.
pub async fn dispatch(app: &AppHandle, cmd: &str, args: Value) -> Result<Value, String> {
    let st = app.state::<AppState>();
    match cmd {
        "ping" => to_json("pong"),
        "dash" => {
            debug("dash");
            let outages: Vec<history::Outage> = lock(&st.outages).log.iter().rev().take(5).cloned().collect();
            let idle = agent_idle(&lock(&st.cfg).awake);
            let (awake_trigger, awake_stats, awake_why, agents) = {
                let rt = lock(&st.awake_rt);
                let running = rt.started.filter(|_| rt.active).map_or(0, |t| t.elapsed().as_secs());
                (rt.by_trigger, (rt.sessions, rt.total_secs + running), rt.why.clone(), rt.agents.view(idle))
            };
            // One statement per lock: guards made inside the struct literal below would live to the
            // end of it, and `lid_view` locks `cfg` again (a self-deadlock that froze the dashboard).
            let snap = lock(&st.snap).clone();
            let ping = lock(&st.ping).view();
            let paused = lock(&st.cfg).paused;
            to_json(Dash {
                snap,
                ping,
                paused,
                version: env!("CARGO_PKG_VERSION"),
                awake: awake_on(&st),
                awake_left: awake_left(&st),
                awake_trigger,
                awake_why,
                agents,
                awake_stats,
                timer: timer_left(&st),
                outages,
                hide: hide::mode(),
                lid: lid_view(&st),
            })
        }
        "settings_get" => {
            debug("settings_get");
            to_json(lock(&st.cfg).clone())
        }
        "settings_set" => {
            let new: Settings = serde_json::from_value(args["settings"].clone()).map_err(|e| e.to_string())?;
            to_json(apply_settings(app, &st, new)?)
        }
        "settings_export" => to_json(serde_json::to_string_pretty(&*lock(&st.cfg)).map_err(|e| e.to_string())?),
        "settings_import" => {
            let new: Settings = serde_json::from_str(str_arg(&args, "json")?).map_err(|e| format!("not a Top Frame settings file: {e}"))?;
            to_json(apply_settings(app, &st, new)?)
        }
        "settings_reset" => to_json(apply_settings(app, &st, Settings::default())?),
        // About 20 ms of process table reading: off the two async workers the ping probes time on.
        "procs" => {
            let a = app.clone();
            to_json(blocking(move || lock(&a.state::<AppState>().procs).get_or_insert_with(stats::Procs::new).top(6)).await?)
        }
        "procs_stop" => {
            *lock(&st.procs) = None;
            st.trim_in.store(3, Relaxed);
            Ok(Value::Null)
        }
        "top_net" => to_json(blocking(tools::top_net).await?),
        "top_energy" => to_json(blocking(tools::top_energy).await?),
        "smart" => to_json(blocking(tools::smart_status).await?),
        "traceroute" => {
            let host = str_arg(&args, "host")?.to_string();
            to_json(blocking(move || tools::traceroute(&host)).await??)
        }
        "speed_test" => to_json(blocking(tools::speed_test).await??),
        "wifi_power" => {
            let on = bool_arg(&args, "on")?;
            blocking(move || tools::wifi_power(on)).await??;
            st.wake();
            Ok(Value::Null)
        }
        // Lets Barwatch read the Wi-Fi network name: the system prompt, or the settings pane
        // once it was answered (or Location Services are off).
        "wifi_name_access" => {
            let status = blocking(wifi::location::status).await?;
            if status == "ask" {
                on_main(app, wifi::location::request).await;
                to_json("asked")
            } else if status == "allowed" {
                to_json("allowed")
            } else {
                open_with_system(wifi::location::SETTINGS_URL)?;
                to_json("settings")
            }
        }
        "update_check" => to_json(blocking(|| tools::check_update(env!("CARGO_PKG_VERSION"))).await??),
        "update_install" => to_json(update_now(app).await?.unwrap_or_else(|| "up to date".into())),
        "dns_info" => to_json(blocking(dns::info).await.unwrap_or_default()),
        "dns_set" => {
            let preset = str_arg(&args, "preset")?.to_string();
            let p2 = preset.clone();
            let msg = blocking(move || dns::set(&p2)).await??;
            *lock(&st.dns_applied) = Some(preset);
            to_json(msg)
        }
        "dns_set_custom" => {
            let servers = str_arg(&args, "servers")?.to_string();
            let s2 = servers.clone();
            let msg = blocking(move || dns::set_custom(&s2)).await??;
            *lock(&st.dns_applied) = Some(format!("custom:{servers}"));
            to_json(msg)
        }
        "dns_flush" => {
            blocking(dns::flush).await??;
            to_json("DNS cache flushed")
        }
        "hide_status" => to_json(hide::status()),
        "hide_mode" => {
            if !hide::supported() {
                return Err(hide::status().note);
            }
            let mode = parse_mode(str_arg(&args, "mode")?)?;
            if !lock(&st.cfg).hide.enabled {
                if mode != hide::Mode::Hidden {
                    return Err(NOTHING_HIDDEN.into());
                }
                hide_enable(app);
                return to_json(hide::status());
            }
            let cfg = lock(&st.cfg).hide.clone();
            let gen = st.hide_gen.fetch_add(1, Relaxed) + 1;
            let (a, secs) = (app.clone(), cfg.auto_rehide_s);
            on_main(app, move || do_hide(&a, mode, &cfg)).await.ok_or("timed out talking to the menu bar")??;
            if mode != hide::Mode::Hidden {
                schedule_rehide(app, gen, secs);
            }
            to_json(hide::status())
        }
        // Kept for older UI code: `on = true` hides, `false` reveals everything.
        "hide_set" => {
            let mode = if bool_arg(&args, "on")? { "hidden" } else { "all" };
            Box::pin(dispatch(app, "hide_mode", json!({ "mode": mode }))).await
        }
        // Icons are drawn with AppKit, so on the main thread.
        "running_apps" => {
            let apps = on_main(app, || hide::running_apps(true)).await.ok_or("timed out reading the running apps")?;
            st.trim_in.store(2, Relaxed); // the icons are big, short-lived allocations
            to_json(apps)
        }
        // Restarts the system's own menu bar items so a new icon spacing shows at once.
        "menubar_restart" => {
            blocking(|| std::process::Command::new("/usr/bin/killall").args(["ControlCenter", "SystemUIServer"]).status())
                .await?
                .map_err(|e| e.to_string())?;
            to_json("Restarted the system's menu bar items. Other apps pick up the spacing when they restart.")
        }
        "proc_quit" => {
            let pid = args.get("pid").and_then(Value::as_i64).ok_or("missing pid")?;
            let pid = quit_target(pid).ok_or("refusing to quit that process")?;
            // SAFETY: a plain SIGTERM; the kernel refuses processes this user does not own.
            if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
                to_json("asked to quit")
            } else {
                Err(std::io::Error::last_os_error().to_string())
            }
        }
        "power_action" => {
            let action = str_arg(&args, "action")?.to_string();
            to_json(blocking(move || tools::power_now(&action)).await??)
        }
        "awake_start" => {
            let m = args.get("minutes").and_then(Value::as_u64).unwrap_or(0).min(1440);
            awake_start(app, (m > 0).then_some(m * 60), false);
            to_json(awake_on(&st))
        }
        // The dashboard process reports when it hides (kept ready) and shows again.
        "ui_state" => {
            let shown = bool_arg(&args, "shown")?;
            let was_hidden = st.pop_hidden.swap(!shown, Relaxed);
            if shown && was_hidden {
                st.ui_open.fetch_add(1, Relaxed);
            } else if !shown && !was_hidden {
                st.ui_open.fetch_sub(1, Relaxed);
                st.closed_at.store(st.now_ms(), Relaxed);
                *lock(&st.procs) = None;
                st.trim_in.store(3, Relaxed);
            }
            st.wake();
            Ok(Value::Null)
        }
        "ui_take" => to_json(lock(&st.ui_req).take()),
        // Saved daily totals (today's running numbers are in the snapshot).
        "usage_history" => {
            let u = history::Usage::load(&st.data_dir.join("usage.json"));
            to_json(json!({ "days": u.days, "app_days": u.app_days }))
        }
        "charge_get" => charge_json(&["get"]).await,
        "charge_set" => {
            let p = args.get("limit").and_then(Value::as_u64).filter(|p| (50..=100).contains(p)).ok_or("limit: 50-100")?.to_string();
            charge_json(&["set", &p]).await
        }
        "charge_full" => charge_json(&["full"]).await,
        "lid_status" => to_json(lid_view(&st)),
        "lid_arm" | "lid_disarm" | "lid_skip" | "lid_cancel" | "lid_preview" | "lid_test" => {
            match cmd {
                "lid_arm" => {
                    let m = args.get("minutes").and_then(Value::as_u64).unwrap_or(0).min(10_080);
                    lid_arm(app, (m > 0).then_some(m * 60))?;
                }
                "lid_disarm" => lid_disarm(app, "from Top Frame"),
                "lid_skip" => lid_skip(app, bool_arg(&args, "on")?),
                "lid_cancel" => lid_cancel(app),
                "lid_preview" => {
                    let cfg = lock(&st.cfg).lid.clone(); // a guard held across the call would deadlock `lid_countdown`
                    lid_countdown(app, &cfg, true);
                }
                _ => lid_test(app, args.get("seconds").and_then(Value::as_u64).unwrap_or(20).clamp(1, 300))?,
            }
            to_json(lid_view(&st))
        }
        "lid_report" => to_json(lid_report(&st)),
        "lid_helper_install" => {
            blocking(tools::helper_install).await??;
            lid_log(&st, "power helper installed: no more password prompts");
            *lock(&st.nosleep) = None;
            sync_nosleep(app);
            to_json(lid_view(&st))
        }
        "lid_helper_remove" => {
            lid_disarm(app, "the power helper was removed");
            let _ = std::fs::remove_file(lid_auto_file(&st));
            blocking(tools::helper_uninstall).await??;
            lid_log(&st, "power helper removed");
            *lock(&st.nosleep) = None;
            to_json(lid_view(&st))
        }
        // Trial run from the settings: the real script, no power action, BARWATCH_LID_TEST=1.
        "lid_hook_test" => {
            let path = str_arg(&args, "path")?.to_string();
            let secs = args.get("timeout").and_then(Value::as_u64).unwrap_or(5).clamp(1, 30) as u32;
            let action = lock(&st.cfg).lid.action.clone();
            let msg = blocking(move || tools::run_hook(&path, &action, secs, true)).await??;
            lid_log(&st, format!("hook test {msg}"));
            to_json(format!("The script {msg}."))
        }
        "awake_lid_set" => {
            let (on, agents) = (bool_arg(&args, "on")?, args.get("agents").and_then(Value::as_bool).unwrap_or(false));
            let a = app.clone();
            to_json(blocking(move || set_awake_lid(&a, agents, on)).await??)
        }
        "awake_set" => {
            awake_set(app, bool_arg(&args, "on")?);
            to_json(awake_on(&st))
        }
        "timer_start" => {
            let secs = args
                .get("secs")
                .and_then(Value::as_u64)
                .filter(|s| (1..=86_400).contains(s))
                .ok_or("timer length must be 1 second to 24 hours")?;
            timer_start(app, secs);
            Ok(Value::Null)
        }
        "timer_stop" => {
            timer_stop(&st);
            Ok(Value::Null)
        }
        "icon_spacing_set" => icon_spacing(args.get("px").and_then(Value::as_u64).map(|n| n as u32)),
        // `null`: not set, macOS's own spacing.
        "icon_spacing_get" => to_json(
            tools::run_timeout("/usr/bin/defaults", &["-currentHost", "read", "-globalDomain", "NSStatusItemSpacing"], 5)
                .and_then(|s| s.trim().parse::<u32>().ok()),
        ),
        "diagnostics" => to_json(diagnostics(&st)),
        "autostart_get" => to_json(app.autolaunch().is_enabled().unwrap_or(false)),
        "autostart_set" => {
            let on = bool_arg(&args, "on")?;
            let a = app.autolaunch();
            (if on { a.enable() } else { a.disable() }).map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "open_url" => {
            let url = str_arg(&args, "url")?;
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err("only http(s) links can be opened".into());
            }
            open_with_system(url)
        }
        // macOS 26+ asks you to allow each app's menu bar items in System Settings.
        "open_menubar_settings" => open_with_system("x-apple.systempreferences:com.apple.ControlCenter-Settings.extension"),
        "open_settings" => {
            match args.get("section").and_then(Value::as_str).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase())) {
                Some(section) => ui::open_section(app, section),
                None => ui::open(app, "settings", None),
            }
            Ok(Value::Null)
        }
        "cli" => cli_action(app, str_arg(&args, "action")?, args.get("arg").and_then(Value::as_str).unwrap_or("")).await,
        "quit" => {
            app.exit(0);
            Ok(Value::Null)
        }
        other => Err(format!("unknown command `{other}`")),
    }
}

// ------------------------------------------------------------------ entry

pub fn run() {
    // One tray process per user: a second launch just exits.
    if rpc::another_instance_running() {
        return;
    }
    // Two workers are plenty for a handful of ping/DNS tasks and keep the thread count low.
    let rt =
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("bw-async").enable_all().build().expect("tokio runtime");
    tauri::async_runtime::set(rt.handle().clone()); // `rt` lives until the process exits

    let app = tauri::Builder::default()
        // Preserve the existing launch-at-login registration across the app rename.
        .plugin(tauri_plugin_autostart::Builder::new().app_name("Barwatch").build())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle().clone();
            let data_dir = handle.path().app_config_dir()?;
            let cfg_path = data_dir.join("settings.json");
            let first_run = !cfg_path.exists();
            let mut cfg = Settings::load(&cfg_path);
            // Switched on before the helper existed (or its password dialog was cancelled): it
            // never worked, so show it as off; switching it on again installs the helper.
            if (cfg.awake.lid || cfg.awake.agent_lid) && !tools::helper_installed() {
                (cfg.awake.lid, cfg.awake.agent_lid) = (false, false);
                let _ = cfg.save(&cfg_path);
            }
            let shared = Arc::new(Mutex::new(ping::Shared::default()));
            let tasks = ping::start(&shared, &cfg);
            app.manage(AppState {
                cfg: Mutex::new(Arc::new(cfg.clone())),
                cfg_path,
                snap: Mutex::new(Arc::new(stats::Snapshot::default())),
                ping: shared,
                tasks: Mutex::new(tasks),
                ui_open: AtomicUsize::new(0),
                closed_at: AtomicU64::new(0),
                // Trim start-up garbage back to the OS after the first few ticks.
                trim_in: AtomicU32::new(3),
                pop_pid: Mutex::new(None),
                pop_hidden: AtomicBool::new(false),
                ui_req: Mutex::new(None),
                set_pid: Mutex::new(None),
                sampler: OnceLock::new(),
                procs: Mutex::new(None),
                menu: OnceLock::new(),
                bar: Mutex::new(bar::Bar::default()),
                hide_gen: AtomicU64::new(0),
                hover_gen: AtomicU64::new(0),
                timer: Mutex::new(None),
                awake: Mutex::new(None),
                awake_rt: Mutex::new(AwakeRt::default()),
                lid: Mutex::new(LidRt::default()),
                nosleep: Mutex::new(None),
                helper_starting: AtomicBool::new(false),
                alerts: Mutex::new(alerts::Engine::default()),
                outages: Mutex::new(history::Outages::load(&data_dir.join("outages.json"))),
                dns_applied: Mutex::new(None),
                dns_restore: Mutex::new(None),
                data_dir,
                started: Instant::now(),
            });

            let parts = build_menu(&handle, &cfg)?;
            let st = handle.state::<AppState>();
            bar::rebuild(&handle, &mut lock(&st.bar), &cfg, &parts.menu)?;
            let _ = st.menu.set(parts);
            handle.on_menu_event(|app, ev| on_menu(app, ev.id().as_ref()));
            rpc::serve(handle.clone());
            // The login item stores the app's path: re-point it at this copy, which may have moved.
            let auto = handle.autolaunch();
            if auto.is_enabled().unwrap_or(false) {
                let _ = auto.enable();
            }
            spawn_sampler(handle.clone());
            spawn_updater(&handle);
            #[cfg(target_os = "macos")]
            if cfg.dock_icon {
                let _ = handle.set_dock_visibility(true);
            }

            {
                // Global shortcuts work on every Mac; the hide ones only where hiding does.
                use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
                let (opt, all) = (Modifiers::ALT | Modifiers::SUPER, Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER);
                // (modifiers, key, needs hiding to work, action)
                type Key = (Modifiers, Code, bool, fn(&AppHandle));
                let keys: [Key; 5] = [
                    (opt, Code::Comma, true, hide_toggle),
                    (all, Code::Comma, true, hide_reveal_all),
                    (opt, Code::Period, false, |a| ui::open(a, "popover", None)),
                    (opt, Code::KeyK, true, |a| ui::open_section_popover(a, "search")),
                    (opt, Code::KeyA, false, awake_toggle),
                ];
                handle.plugin(
                    tauri_plugin_global_shortcut::Builder::new()
                        .with_handler(move |app, sc, ev| {
                            if ev.state() == ShortcutState::Pressed {
                                if let Some(k) = keys.iter().find(|k| sc.matches(k.0, k.1)) {
                                    k.3(app);
                                }
                            }
                        })
                        .build(),
                )?;
                // A taken shortcut is not an error worth failing start-up for.
                for k in keys.iter().filter(|k| !k.2 || hide::supported()) {
                    let _ = handle.global_shortcut().register(Shortcut::new(Some(k.0), k.1));
                }
                if cfg.hide.enabled && hide::supported() {
                    hide_after_placed(&handle, hide::Mode::Hidden);
                    sync_mouse(&handle, &cfg.hide);
                }
            }
            // First launch: write the defaults (so this happens once) and say hello.
            if first_run && std::env::var_os("BARWATCH_NO_WELCOME").is_none() {
                let _ = cfg.save(&st.cfg_path);
                ui::welcome(&handle);
            }
            // Once armed with the helper in place, it arms itself at every launch (no password).
            let auto = tools::helper_installed() && lid_auto_file(&st).exists();
            if cfg.lid.armed || cfg.lid.arm_at_launch || auto {
                match lid_arm(&handle, None) {
                    Ok(()) if !cfg.lid.armed => alerts::notify(
                        "Lid action armed",
                        &format!("Closing the lid will {}. Disarm it from the menu bar.", lid_action_name(&cfg.lid.action)),
                    ),
                    Ok(()) => {}
                    Err(e) => eprintln!("barwatch: lid action: {e}"),
                }
            }
            if cfg.awake.start_at_launch {
                awake_set(&handle, true);
            }
            // `--show` opens the settings window right away (handy for CLI launches).
            if std::env::args().any(|a| a == "--show") {
                ui::open(&handle, "settings", None);
                if std::env::var_os("BARWATCH_DEBUG").is_some() {
                    // Memory measurements: close the window again to prove the web view is freed.
                    let h = handle.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(14)).await;
                        ui::close_all(&h);
                    });
                }
            }
            Ok(())
        })
        .build(crate::context())
        .expect("failed to build Top Frame");

    app.run(|app, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Ready => {
            if lock(&app.state::<AppState>().cfg).dock_icon {
                crate::dock::watch();
            }
        }
        // Never quit just because no window is open.
        RunEvent::ExitRequested { api, code, .. } if code.is_none() => api.prevent_exit(),
        RunEvent::Exit => {
            ui::close_all(app);
            // Releasing the assertion explicitly is polite; macOS also drops it when we exit.
            hide::deactivate();
            let _ = std::fs::remove_file(rpc::socket_path());
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => ui::open(app, "popover", None),
        // `barwatch://toggle`, `barwatch://reveal-all`, `barwatch://timer?minutes=25`, ...
        RunEvent::Opened { urls } => {
            for url in urls.iter().filter(|u| u.scheme() == "barwatch") {
                let action = url.host_str().unwrap_or("").to_string();
                // Every query value, in order: `move?icon=Tailscale&to=hidden` is "Tailscale hidden".
                let arg = url.query_pairs().map(|(_, v)| v.into_owned()).collect::<Vec<_>>().join(" ");
                if !url_allowed(&action, &arg) {
                    alerts::notify(
                        "Link ignored",
                        &format!("barwatch://{action} links are off for safety. Use the menu or `barwatch {action}`."),
                    );
                    continue;
                }
                let a = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = cli_action(&a, &action, &arg).await;
                });
            }
        }
        _ => {
            let _ = app;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_quit_never_signals_everything() {
        assert_eq!(quit_target(4_294_967_295), None, "wraps to -1: every process of this user");
        assert_eq!(quit_target(4_294_967_296), None, "wraps to 0: our process group");
        assert_eq!(quit_target(-1), None);
        assert_eq!(quit_target(1), None);
        assert_eq!(quit_target(i64::from(std::process::id())), None);
        assert_eq!(quit_target(4242), Some(4242));
    }

    #[test]
    fn links_cannot_arm_the_lid_action() {
        for (action, arg) in [("lid", ""), ("lid", "on"), ("lid", "60"), ("lid", "preview"), ("charge", "80"), ("charge", "")] {
            assert!(!url_allowed(action, arg), "{action} {arg}");
        }
        for (action, arg) in [("lid", "off"), ("lid", "cancel"), ("toggle", ""), ("timer", "25"), ("move", "Tailscale hidden")] {
            assert!(url_allowed(action, arg), "{action} {arg}");
        }
    }

    #[test]
    fn reading_an_ended_timer_keeps_it_for_the_finishing_task() {
        let ended = Mutex::new(Instant::now().checked_sub(Duration::from_secs(1)).map(|end| (end, 60)));
        assert_eq!(timer_left_of(&ended), None);
        assert!(lock(&ended).is_some(), "a sampler tick between the end and the wake-up must not swallow the alert");
        let running = Mutex::new(Some((Instant::now() + Duration::from_secs(90), 120)));
        assert!(matches!(timer_left_of(&running), Some((89..=90, 120))));
    }

    #[test]
    fn spans_read_naturally() {
        assert_eq!((span(45), span(1500), span(7200), span(5400)), ("1 min".into(), "25 min".into(), "2 h".into(), "1 h 30 min".into()));
    }
}
