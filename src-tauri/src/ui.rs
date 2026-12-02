//! The dashboard and settings windows live in a second, short-lived process of this binary
//! (`barwatch --ui popover|settings`). The tray process spawns it on demand and never loads
//! a web view itself, so idle memory stays flat no matter how often the UI was opened.

use crate::{app::AppState, bar, ping::lock, rpc};
use serde_json::Value;
use std::{
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering::Relaxed},
    thread,
};
use tauri::{AppHandle, Manager, PhysicalPosition, Rect, WebviewUrl, WebviewWindowBuilder, WindowEvent};

const POP_W: f64 = 400.0;
const POP_H: f64 = 660.0;

// ------------------------------------------------------------------ tray process side

/// `x,y,w,h` in physical pixels: the clicked status item.
pub fn parse_anchor(s: &str) -> Option<[f64; 4]> {
    let v: Vec<f64> = s.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    (v.len() == 4 && v.iter().all(|n| n.is_finite())).then(|| [v[0], v[1], v[2], v[3]])
}

/// Opens the dashboard (`popover`) or the settings window. The dashboard toggles; opening
/// settings again restarts it, which brings it to the front.
pub fn open(app: &AppHandle, kind: &'static str, anchor: Option<Rect>) {
    open_with(app, kind, anchor, false, None);
}

/// Opens the dashboard on one card or panel (`search`, `cpu`, ...).
pub fn open_section_popover(app: &AppHandle, focus: &str) {
    open_with(app, "popover", None, false, Some(focus));
}

/// Opens the settings window on one section (`lid`, `awake`, ...).
pub fn open_section(app: &AppHandle, section: &str) {
    open_with(app, "settings", None, false, Some(section));
}

/// First launch: the settings window with a short welcome on top.
pub fn welcome(app: &AppHandle) {
    open_with(app, "settings", None, true, None);
}

/// A click on a menu bar item: the dashboard opens on that module's card.
pub fn open_at(app: &AppHandle, anchor: Rect, module: &str) {
    open_with(app, "popover", Some(anchor), false, Some(module));
}

/// What a kept dashboard shows when it comes back: (anchor, module to focus).
pub type Reopen = (Option<[f64; 4]>, Option<String>);

fn anchor_arr(r: Rect) -> [f64; 4] {
    let (p, s): (PhysicalPosition<f64>, tauri::PhysicalSize<f64>) = (r.position.to_physical(1.0), r.size.to_physical(1.0));
    [p.x, p.y, s.width, s.height]
}

fn open_with(app: &AppHandle, kind: &'static str, anchor: Option<Rect>, welcome: bool, focus: Option<&str>) {
    let st = app.state::<AppState>();
    // A dashboard kept ready after closing: wake it instead of starting WebKit again.
    if kind == "popover" && st.pop_hidden.load(Relaxed) {
        if st.now_ms().saturating_sub(st.closed_at.load(Relaxed)) < 250 {
            return;
        }
        if let Some(pid) = *lock(&st.pop_pid) {
            let a = anchor.or_else(|| bar::anchor(&lock(&st.bar))).map(anchor_arr);
            *lock(&st.ui_req) = Some((a, focus.map(str::to_owned)));
            // SAFETY: a plain signal to our own child process.
            if unsafe { libc::kill(pid as i32, libc::SIGUSR1) } == 0 {
                return;
            }
            *lock(&st.ui_req) = None;
        }
    }
    let slot = if kind == "popover" { &st.pop_pid } else { &st.set_pid };
    if let Some(pid) = lock(slot).take() {
        terminate(pid);
        if kind == "popover" {
            return;
        }
    }
    // A click on the status item while the dashboard is open first blurs (closes) it; do not reopen.
    if kind == "popover" && st.now_ms().saturating_sub(st.closed_at.load(Relaxed)) < 250 {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let mut cmd = Command::new(exe);
    cmd.arg("--ui").arg(kind).env("BARWATCH_SOCK", rpc::socket_path()).stdin(Stdio::null()).stdout(Stdio::null());
    if welcome {
        cmd.arg("--welcome");
    }
    if let Some(f) = focus {
        cmd.arg("--focus").arg(f);
    }
    if kind == "popover" {
        let cfg = lock(&st.cfg);
        cmd.arg("--material").arg(&cfg.material).arg("--keep").arg(cfg.ui_keep_s.to_string());
    }
    if let Some(r) = anchor.or_else(|| bar::anchor(&lock(&st.bar))) {
        let [x, y, w, h] = anchor_arr(r);
        cmd.arg("--anchor").arg(format!("{x},{y},{w},{h}"));
    }
    let Ok(mut child) = cmd.spawn() else { return };
    let pid = child.id();
    *lock(slot) = Some(pid);
    st.ui_open.fetch_add(1, Relaxed);
    st.wake();
    let app = app.clone();
    let _ = thread::Builder::new().name("bw-ui-wait".into()).stack_size(128 * 1024).spawn(move || {
        let _ = child.wait();
        let st = app.state::<AppState>();
        // A hidden (kept ready) dashboard was already taken off the count.
        if !(kind == "popover" && st.pop_hidden.swap(false, Relaxed)) {
            st.ui_open.fetch_sub(1, Relaxed);
        }
        let slot = if kind == "popover" { &st.pop_pid } else { &st.set_pid };
        let mut g = lock(slot);
        if *g == Some(pid) {
            *g = None;
        }
        drop(g);
        if kind == "popover" {
            st.closed_at.store(st.now_ms(), Relaxed);
        }
        *lock(&st.procs) = None;
        st.trim_in.store(3, Relaxed);
        st.wake();
    });
}

fn terminate(pid: u32) {
    // SAFETY: plain signal to a child process we spawned; a stale pid just fails with ESRCH.
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
}

/// Closes any open UI process (used on quit).
pub fn close_all(app: &AppHandle) {
    let st = app.state::<AppState>();
    for slot in [&st.pop_pid, &st.set_pid] {
        if let Some(pid) = lock(slot).take() {
            terminate(pid);
        }
    }
}

// ------------------------------------------------------------------ UI process side

#[tauri::command]
async fn rpc(cmd: String, args: Option<Value>) -> Result<Value, String> {
    rpc::call(&cmd, args.unwrap_or(Value::Null)).await
}

#[tauri::command]
fn close_window(w: tauri::WebviewWindow) {
    dismiss(&w);
}

/// Seconds a closed dashboard stays ready (`--keep`); 0 closes it for real.
static KEEP_S: AtomicU64 = AtomicU64::new(0);
/// Bumped on every show, so an older "free it now" timer can tell it was overtaken.
static SHOWN_GEN: AtomicU64 = AtomicU64::new(0);
/// Dismissed and kept ready: late "show now" fallbacks must not bring it back.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// Write end of the pipe the SIGUSR1 handler pokes.
static WAKE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_usr1(_: libc::c_int) {
    let fd = WAKE_FD.load(Relaxed);
    if fd >= 0 {
        // SAFETY: write(2) is async-signal-safe; one byte into our own pipe.
        unsafe {
            libc::write(fd, [1u8].as_ptr().cast(), 1);
        }
    }
}

/// Closes the dashboard, or hides it and keeps it ready for `KEEP_S` seconds.
fn dismiss(w: &tauri::WebviewWindow) {
    let keep = KEEP_S.load(Relaxed);
    if keep == 0 || w.label() != "popover" {
        let _ = w.close();
        return;
    }
    if !w.is_visible().unwrap_or(false) {
        return;
    }
    HIDDEN.store(true, Relaxed);
    let _ = w.hide();
    let _ = w.eval("window.__hidden=true");
    tauri::async_runtime::spawn(async { rpc::call("ui_state", serde_json::json!({ "shown": false })).await });
    let gen = SHOWN_GEN.load(Relaxed);
    let w2 = w.clone();
    let _ = thread::Builder::new().name("bw-keep".into()).stack_size(64 * 1024).spawn(move || {
        thread::sleep(std::time::Duration::from_secs(keep));
        if SHOWN_GEN.load(Relaxed) == gen {
            let w3 = w2.clone();
            let _ = w2.run_on_main_thread(move || {
                if SHOWN_GEN.load(Relaxed) == gen {
                    let _ = w3.close();
                }
            });
        }
    });
}

/// Puts the dashboard under its status item, kept on the monitor.
fn place(w: &tauri::WebviewWindow, a: [f64; 4]) {
    let scale = w.scale_factor().unwrap_or(1.0);
    // The status item's monitor, not the window's: with two displays they differ.
    let mon = w.monitor_from_point(a[0] + a[2] / 2.0, a[1]).ok().flatten().or_else(|| w.current_monitor().ok().flatten());
    let (mx, mw) = mon.map_or((0.0, f64::MAX / 4.0), |m| (m.position().x as f64, m.size().width as f64));
    let x = popover_x(a[0], a[2], POP_W * scale, mx, mw, 8.0 * scale);
    let _ = w.set_position(PhysicalPosition::new(x, a[1] + a[3] + 4.0 * scale));
}

/// SIGUSR1 from the tray process: show the kept dashboard again, where and how it asks.
fn listen_for_reopen(app: tauri::AppHandle) {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: plain pipe(2) and signal(2); the handler only writes one byte.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return;
        }
        WAKE_FD.store(fds[1], Relaxed);
        libc::signal(libc::SIGUSR1, on_usr1 as *const () as libc::sighandler_t);
    }
    let _ = thread::Builder::new().name("bw-reopen".into()).stack_size(128 * 1024).spawn(move || loop {
        let mut b = [0u8; 1];
        // SAFETY: reading into a one-byte buffer from our own pipe.
        if unsafe { libc::read(fds[0], b.as_mut_ptr().cast(), 1) } != 1 {
            return;
        }
        let req = tauri::async_runtime::block_on(rpc::call("ui_take", Value::Null)).ok();
        let (anchor, focus) = req.and_then(|v| serde_json::from_value::<Option<Reopen>>(v).ok().flatten()).unwrap_or((None, None));
        let focus = focus.filter(|f| (1..=12).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_lowercase())).unwrap_or_default();
        let a = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Some(w) = a.get_webview_window("popover") else { return };
            SHOWN_GEN.fetch_add(1, Relaxed);
            HIDDEN.store(false, Relaxed);
            if let Some(r) = anchor {
                place(&w, r);
            }
            tauri::async_runtime::spawn(async { rpc::call("ui_state", serde_json::json!({ "shown": true })).await });
            // The page refreshes, then shows the window (popover_ready); the timer is a fallback.
            let _ = w.eval(format!("window.__reopen && window.__reopen('{focus}')"));
            let w2 = w.clone();
            let _ = thread::Builder::new().name("bw-show".into()).stack_size(64 * 1024).spawn(move || {
                thread::sleep(std::time::Duration::from_millis(400));
                let w3 = w2.clone();
                let _ = w2.run_on_main_thread(move || popover_ready(w3));
            });
        });
    });
}

/// The dashboard stays hidden until its first frame exists (no white flash); the page calls this
/// once it has rendered. Idempotent, so the start-up fallback below can call it too.
#[tauri::command]
fn popover_ready(w: tauri::WebviewWindow) {
    if HIDDEN.load(Relaxed) || w.is_visible().unwrap_or(true) {
        return;
    }
    let _ = w.show();
    let _ = w.set_focus();
    #[cfg(target_os = "macos")]
    {
        // The shadow follows the drawn shape, so refresh it once the first frame is on screen.
        let w2 = w.clone();
        let _ = thread::Builder::new().name("bw-shadow".into()).stack_size(64 * 1024).spawn(move || {
            thread::sleep(std::time::Duration::from_millis(120));
            let w3 = w2.clone();
            let _ = w2.run_on_main_thread(move || invalidate_shadow(&w3));
        });
    }
}

/// Corner radius of the dashboard panel; the page's `.app` uses the same value.
const POP_RADIUS: f64 = 26.0;

/// The dashboard is always opaque: Liquid Glass and the frosted blur were removed in 0.9
/// (about 200 MB more graphics memory while open). Old settings asking for them get this.
fn effective_material(_: &str) -> &'static str {
    "solid"
}

/// Clear window with a shadow; the opaque page draws the rounded panel.
#[cfg(target_os = "macos")]
fn apply_material(w: &tauri::WebviewWindow, _: &'static str, radius: f64) -> &'static str {
    use objc2::{
        class, msg_send,
        runtime::{AnyObject, Bool},
    };
    if let Ok(ptr) = w.ns_window() {
        // SAFETY: live NSWindow on the main thread (the setup closure); documented setters only.
        unsafe {
            let win = ptr.cast::<AnyObject>();
            let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
            let _: () = msg_send![win, setOpaque: Bool::NO];
            let _: () = msg_send![win, setBackgroundColor: clear];
            let _: () = msg_send![win, setHasShadow: Bool::YES];
        }
    }
    round_corners(w, radius);
    "solid"
}

/// Opaque page, rounded window: a clear window whose layer-backed content view clips to a rounded
/// rectangle. Cheap: an opaque page keeps the WebKit GPU process small.
#[cfg(target_os = "macos")]
fn round_corners(w: &tauri::WebviewWindow, radius: f64) {
    use objc2::{
        msg_send,
        runtime::{AnyObject, Bool},
    };
    let Ok(ptr) = w.ns_window() else { return };
    // SAFETY: live NSWindow on the main thread; documented NSView / CALayer setters only.
    unsafe {
        let view: *mut AnyObject = msg_send![ptr.cast::<AnyObject>(), contentView];
        if view.is_null() {
            return;
        }
        let _: () = msg_send![view, setWantsLayer: Bool::YES];
        let layer: *mut AnyObject = msg_send![view, layer];
        if !layer.is_null() {
            let _: () = msg_send![layer, setCornerRadius: radius];
            let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn apply_material(_: &tauri::WebviewWindow, _: &'static str, _: f64) -> &'static str {
    "solid"
}

#[cfg(target_os = "macos")]
fn invalidate_shadow(w: &tauri::WebviewWindow) {
    use objc2::{msg_send, runtime::AnyObject};
    if let Ok(ptr) = w.ns_window() {
        // SAFETY: main thread (run_on_main_thread), live NSWindow.
        unsafe {
            let _: () = msg_send![ptr.cast::<AnyObject>(), invalidateShadow];
        }
    }
}

/// Left edge of the dashboard: centred under the status item, kept `margin` inside the monitor.
pub fn popover_x(anchor_x: f64, anchor_w: f64, win_w: f64, mon_x: f64, mon_w: f64, margin: f64) -> f64 {
    (anchor_x + anchor_w / 2.0 - win_w / 2.0).clamp(mon_x + margin, (mon_x + mon_w - win_w - margin).max(mon_x + margin))
}

pub fn run_child(kind: &str, anchor: Option<[f64; 4]>, welcome: bool, focus: Option<&str>, material: &str, keep_s: u64) {
    KEEP_S.store(keep_s.min(120), Relaxed);
    let material = effective_material(material);
    // Module ids are short lowercase words; anything else never reaches the page script.
    let focus = focus.filter(|f| (1..=12).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_lowercase())).map(str::to_owned);
    // Never outlive the tray process (it may be killed without a chance to clean up).
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() };
    let _ = thread::Builder::new().name("bw-watchdog".into()).stack_size(64 * 1024).spawn(move || loop {
        thread::sleep(std::time::Duration::from_secs(2));
        // SAFETY: as above.
        if unsafe { libc::getppid() } != parent {
            std::process::exit(0);
        }
    });
    let popover = kind == "popover";
    let tauri_app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![rpc, close_window, popover_ready])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let label = if popover { "popover" } else { "settings" };
            let script = format!(
                "window.__VIEW='{label}';{}{}{}",
                if welcome { "window.__WELCOME=true;" } else { "" },
                focus.as_deref().map(|f| format!("window.__FOCUS='{f}';")).unwrap_or_default(),
                if popover { format!("window.__MATERIAL='{material}';") } else { String::new() }
            );
            let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into())).initialization_script(&script);
            let w = if popover {
                builder
                    .title("Top Frame")
                    .inner_size(POP_W, POP_H)
                    .resizable(false)
                    .decorations(false)
                    .transparent(material != "solid")
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .visible(false)
                    .build()?
            } else {
                // The native file-drop handler would swallow the layout editor's in-page drag and drop.
                builder
                    .title("Top Frame")
                    .inner_size(800.0, 600.0)
                    .min_inner_size(660.0, 460.0)
                    .center()
                    .disable_drag_drop_handler()
                    .build()?
            };
            if popover {
                listen_for_reopen(app.handle().clone());
                let applied = apply_material(&w, material, POP_RADIUS);
                if applied != material {
                    // The native material could not be set up: let the page paint its own panel.
                    let _ = w.eval(format!("window.__MATERIAL='{applied}';document.documentElement.dataset.m='{applied}'"));
                }
                if let Some(a) = anchor {
                    place(&w, a);
                }
                let w2 = w.clone();
                w.on_window_event(move |e| {
                    // BARWATCH_KEEP_OPEN=1 keeps it open (memory measurements, screenshots).
                    if let (WindowEvent::Focused(false), None) = (e, std::env::var_os("BARWATCH_KEEP_OPEN")) {
                        dismiss(&w2);
                    }
                });
                // The page shows the window once it has drawn; if it never does (script error), show it anyway.
                let w3 = w.clone();
                let _ = thread::Builder::new().name("bw-show".into()).stack_size(64 * 1024).spawn(move || {
                    thread::sleep(std::time::Duration::from_millis(2000));
                    let w4 = w3.clone();
                    let _ = w3.run_on_main_thread(move || popover_ready(w4));
                });
            } else {
                let _ = w.set_focus();
            }
            Ok(())
        })
        .build(crate::context())
        .expect("failed to build the Top Frame UI");
    // The process ends when its only window closes.
    tauri_app.run(|_, _| {});
}

/// The Lid Page (from Lidkill): `url` in a window locked to its site, with the countdown and a
/// Cancel button on top. A short-lived process of its own, ended by the tray when the countdown
/// stops; Cancel asks the tray to stop it. `label` is the action's name, or "preview".
pub fn run_lidpage(url: &str, secs: u64, label: &str) {
    let (Ok(start), true) = (url.parse::<tauri::Url>(), crate::settings::valid_page_url(url)) else { return };
    let host = start.host_str().unwrap_or_default().to_string();
    let end = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) + secs * 1000;
    let label = serde_json::to_string(label).unwrap_or_default();
    let script = format!(
        r#"(()=>{{const end={end},act={label};const add=()=>{{if(document.getElementById("__bwlid"))return;const d=document.createElement("div");d.id="__bwlid";d.style.cssText="position:fixed;z-index:2147483647;left:50%;top:14px;transform:translateX(-50%);background:rgba(24,24,27,.94);color:#fff;font:600 15px -apple-system,system-ui;padding:9px 10px 9px 16px;border-radius:12px;display:flex;gap:14px;align-items:center;box-shadow:0 8px 28px rgba(0,0,0,.4)";const t=document.createElement("span");const b=document.createElement("button");b.textContent="Cancel lid action";b.style.cssText="font:600 14px -apple-system,system-ui;padding:7px 12px;border-radius:8px;border:0;background:#ff453a;color:#fff;cursor:pointer";b.onclick=()=>{{location.href="barwatch-lid://cancel"}};d.append(t,b);(document.body||document.documentElement).append(d);const tick=()=>{{const s=Math.max(0,Math.ceil((end-Date.now())/1000));t.textContent=act==="preview"?"Preview: lid action in "+s+" s":"Top Frame will "+act+" in "+s+" s"}};tick();setInterval(tick,250)}};if(document.readyState==="loading")document.addEventListener("DOMContentLoaded",add);else add()}})();"#
    );
    let app = tauri::Builder::default()
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let host = host.clone();
            let w = WebviewWindowBuilder::new(app, "lidpage", WebviewUrl::External(start.clone()))
                .title("Lid action")
                .inner_size(980.0, 700.0)
                .center()
                .always_on_top(true)
                .initialization_script(&script)
                .on_navigation(move |u| {
                    if u.scheme() == "barwatch-lid" {
                        thread::spawn(|| {
                            let _ = rpc::call_blocking("lid_cancel", Value::Null);
                            std::process::exit(0);
                        });
                        return false;
                    }
                    // The configured site and its subdomains only.
                    let h = u.host_str().unwrap_or_default();
                    u.scheme() == "about" || h == host || h.ends_with(&format!(".{host}"))
                })
                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
                .on_download(|_, _| false)
                .build()?;
            let _ = w.set_focus();
            Ok(())
        })
        .build(crate::context())
        .expect("failed to build the lid page");
    app.run(|_, _| {});
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_parsing() {
        assert_eq!(parse_anchor("1570,0,206.5,66"), Some([1570.0, 0.0, 206.5, 66.0]));
        assert_eq!(parse_anchor("1,2,3"), None);
        assert_eq!(parse_anchor("a,b,c,d"), None);
        assert_eq!(parse_anchor("1,2,3,inf"), None);
    }

    #[test]
    fn popover_stays_on_screen() {
        // centred under a mid-screen item
        assert_eq!(popover_x(1000.0, 100.0, 400.0, 0.0, 3000.0, 10.0), 850.0);
        // item near the right edge: pushed back inside
        assert_eq!(popover_x(2950.0, 50.0, 400.0, 0.0, 3000.0, 10.0), 2590.0);
        // item near the left edge
        assert_eq!(popover_x(0.0, 40.0, 400.0, 0.0, 3000.0, 10.0), 10.0);
        // monitor narrower than the window: never panics
        assert_eq!(popover_x(100.0, 10.0, 400.0, 0.0, 300.0, 10.0), 10.0);
    }
}
