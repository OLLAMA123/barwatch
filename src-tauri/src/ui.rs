//! The dashboard and settings windows live in a second, short-lived process of this binary
//! (`barwatch --ui popover|settings`). The tray process spawns it on demand and never loads
//! a web view itself, so idle memory stays flat no matter how often the UI was opened.

use crate::{app::AppState, bar, ping::lock, rpc};
use serde_json::Value;
use std::{
    process::{Command, Stdio},
    sync::atomic::Ordering::Relaxed,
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
    open_with(app, kind, anchor, false);
}

/// First launch: the settings window with a short welcome on top.
pub fn welcome(app: &AppHandle) {
    open_with(app, "settings", None, true);
}

fn open_with(app: &AppHandle, kind: &'static str, anchor: Option<Rect>, welcome: bool) {
    let st = app.state::<AppState>();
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
    if let Some(r) = anchor.or_else(|| bar::anchor(&lock(&st.bar))) {
        let (p, s): (PhysicalPosition<f64>, tauri::PhysicalSize<f64>) = (r.position.to_physical(1.0), r.size.to_physical(1.0));
        cmd.arg("--anchor").arg(format!("{},{},{},{}", p.x, p.y, s.width, s.height));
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
        st.ui_open.fetch_sub(1, Relaxed);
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
    let _ = w.close();
}

/// The dashboard stays hidden until its first frame exists (no white flash); the page calls this
/// once it has rendered. Idempotent, so the start-up fallback below can call it too.
#[tauri::command]
fn popover_ready(w: tauri::WebviewWindow) {
    if w.is_visible().unwrap_or(true) {
        return;
    }
    #[cfg(target_os = "macos")]
    round_corners(&w, 14.0);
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

/// Rounded, borderless, shadowed panel with public AppKit calls only: a clear window whose
/// layer-backed content view clips the web view to a rounded rectangle.
#[cfg(target_os = "macos")]
fn round_corners(w: &tauri::WebviewWindow, radius: f64) {
    use objc2::{
        class, msg_send,
        runtime::{AnyObject, Bool},
    };
    let Ok(ptr) = w.ns_window() else { return };
    // SAFETY: `ptr` is this process's live NSWindow and we are on the main thread (a sync
    // command); every message is a documented NSWindow / NSView / CALayer setter or getter.
    unsafe {
        let win = ptr.cast::<AnyObject>();
        let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
        let _: () = msg_send![win, setOpaque: Bool::NO];
        let _: () = msg_send![win, setBackgroundColor: clear];
        let _: () = msg_send![win, setHasShadow: Bool::YES];
        let view: *mut AnyObject = msg_send![win, contentView];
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

pub fn run_child(kind: &str, anchor: Option<[f64; 4]>, welcome: bool) {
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
            let script = format!("window.__VIEW='{label}';{}", if welcome { "window.__WELCOME=true;" } else { "" });
            let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into())).initialization_script(&script);
            let w = if popover {
                builder
                    .title("Barwatch")
                    .inner_size(POP_W, POP_H)
                    .resizable(false)
                    .decorations(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .visible(false)
                    .build()?
            } else {
                builder.title("Barwatch").inner_size(800.0, 600.0).min_inner_size(660.0, 460.0).center().build()?
            };
            if popover {
                if let Some(a) = anchor {
                    let scale = w.scale_factor().unwrap_or(1.0);
                    let (mx, mw) = w
                        .current_monitor()
                        .ok()
                        .flatten()
                        .map_or((0.0, f64::MAX / 4.0), |m| (m.position().x as f64, m.size().width as f64));
                    let x = popover_x(a[0], a[2], POP_W * scale, mx, mw, 8.0 * scale);
                    let _ = w.set_position(PhysicalPosition::new(x, a[1] + a[3] + 4.0 * scale));
                }
                let w2 = w.clone();
                w.on_window_event(move |e| {
                    if let WindowEvent::Focused(false) = e {
                        let _ = w2.close();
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
        .expect("failed to build the Barwatch UI");
    // The process ends when its only window closes.
    tauri_app.run(|_, _| {});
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
