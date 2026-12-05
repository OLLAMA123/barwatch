//! Dimble part: hide menu bar icons.
//!
//! macOS 27 hides menu bar items per app through an "assessment mode" assertion in the
//! private MenuBarClientCore framework (the same mechanism Dimble uses). While the
//! assertion is held, everything that is not allow-listed disappears; releasing it brings
//! every icon back. The assertion belongs to this process, so quitting or crashing can
//! never leave the bar hidden.
//!
//! Older macOS versions have no such mechanism and the old "push icons off screen with a
//! huge status item" trick no longer works on macOS 27, so `supported()` is false there.

use crate::settings::HideSettings;
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU8, Ordering::Relaxed},
    sync::OnceLock,
};

/// Bundle id of the bundled app: must always stay visible or the user loses the menu.
pub const OWN_ID: &str = "io.github.ollama123.barwatch";
/// Legacy menu extras (Siri, Time Machine, VPN...) live in this one bundle.
pub const SYSTEM_UI_SERVER: &str = "com.apple.systemuiserver";

/// What the menu bar shows right now.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Only the Visible section.
    Hidden,
    /// Visible + Hidden sections (everything except Always Hidden).
    Revealed,
    /// Everything; nothing is held back.
    All,
}

static MODE: AtomicU8 = AtomicU8::new(2);

/// Where to append the hide/reveal trace, if the app set a path at startup.
static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn set_log_path(p: PathBuf) {
    let _ = LOG_PATH.set(p);
}

/// Appends one line to the hide trace so a stubborn reveal can be diagnosed from the file.
/// Keeps the file to roughly the last 48 KB.
fn log(msg: &str) {
    let Some(path) = LOG_PATH.get() else { return };
    let line = format!("{}  {msg}\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    let mut text = std::fs::read_to_string(path).unwrap_or_default();
    text.push_str(&line);
    if text.len() > 64 * 1024 {
        let cut = text.len() - 48 * 1024;
        let start = text[cut..].find('\n').map(|i| cut + i + 1).unwrap_or(cut);
        text = text[start..].to_string();
    }
    let _ = std::fs::write(path, text);
}

pub fn mode() -> Mode {
    match MODE.load(Relaxed) {
        0 => Mode::Hidden,
        1 => Mode::Revealed,
        _ => Mode::All,
    }
}

fn set_mode(m: Mode) {
    MODE.store(m as u8, Relaxed);
}

#[derive(Serialize, Clone, Debug)]
pub struct Status {
    pub supported: bool,
    pub active: bool,
    pub mode: Mode,
    pub backend: &'static str,
    pub note: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    /// 32 px icon as a `data:` URL, for the layout editor (only when asked for).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// Standard base64 (for `data:` URLs).
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Apps worth listing for the menu bar: Apple's background helpers (loginwindow, coreautha,
/// WebKit's processes...) only add noise; Apple's own menu extras are the system items.
pub fn listed(id: &str, regular: bool) -> bool {
    regular || !id.starts_with("com.apple.")
}

pub fn parse_major(version: &str) -> u32 {
    version.split('.').next().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// (allowed system items, allowed bundle ids) for `mode`. Our own bundle id is always included.
/// `running` are the bundle ids of apps running right now: a reveal allows all of them except the
/// Always Hidden section.
pub fn allowlist(cfg: &HideSettings, own: &str, mode: Mode, running: &[String]) -> (Vec<i32>, Vec<String>) {
    let mut ids = vec![own.to_string()];
    let mut add = |id: &String| {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    };
    cfg.visible.iter().for_each(&mut add);
    if mode == Mode::Revealed {
        running.iter().filter(|id| !cfg.always_hidden.contains(id)).for_each(&mut add);
    }
    (cfg.system_items.clone(), ids)
}

/// Switches the menu bar to `mode`. Main thread only.
pub fn apply(cfg: &HideSettings, mode: Mode) -> Result<usize, String> {
    if mode == Mode::All || !cfg.enabled {
        deactivate();
        return Ok(0);
    }
    let running: Vec<String> = if mode == Mode::Revealed { running_apps(false).into_iter().map(|a| a.id).collect() } else { vec![] };
    let (items, ids) = allowlist(cfg, OWN_ID, mode, &running);
    let allowed = ids.len();
    match activate(&items, &ids) {
        Ok(()) => {
            set_mode(mode);
            log(&format!("apply mode={mode:?} allowed={allowed} running={} enabled={}", running.len(), cfg.enabled));
            Ok(allowed)
        }
        Err(e) => {
            log(&format!("apply mode={mode:?} FAILED: {e}"));
            Err(e)
        }
    }
}

pub fn status() -> Status {
    let supported = imp::supported();
    Status {
        supported,
        active: imp::is_active(),
        mode: mode(),
        backend: if supported { "assessment" } else { "none" },
        note: if supported {
            "Experimental: hides the menu bar items of apps you do not keep visible. Uses a private macOS 27 API (same approach as Dimble)."
                .into()
        } else {
            "Needs macOS 27 or later: older versions have no system hiding mechanism.".into()
        },
    }
}

pub use imp::{activate, is_active, running_apps, supported};

/// Brings every icon back. Main thread only. Safe to call when nothing is hidden.
pub fn deactivate() {
    imp::deactivate();
    set_mode(Mode::All);
    log("deactivate (all icons shown)");
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use block2::RcBlock;
    use objc2::{
        msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject},
        sel,
    };
    use objc2_app_kit::{NSApplicationActivationPolicy, NSWorkspace};
    use objc2_foundation::{NSArray, NSError, NSNumber, NSString};
    use std::{
        cell::RefCell,
        sync::{
            atomic::{AtomicBool, Ordering::Relaxed},
            OnceLock,
        },
    };

    static ACTIVE: AtomicBool = AtomicBool::new(false);
    // Only ever touched on the main thread (see `activate`/`deactivate`).
    thread_local! { static ASSERTION: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) }; }

    pub fn is_active() -> bool {
        ACTIVE.load(Relaxed)
    }

    fn macos_major() -> u32 {
        let mut buf = [0u8; 32];
        let mut len = buf.len();
        // SAFETY: valid NUL-terminated name and a correctly sized buffer.
        let r =
            unsafe { libc::sysctlbyname(c"kern.osproductversion".as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
        if r != 0 {
            return 0;
        }
        parse_major(&String::from_utf8_lossy(&buf[..len.min(buf.len())]).replace('\0', ""))
    }

    fn classes() -> Option<(&'static AnyClass, &'static AnyClass)> {
        static CLASSES: OnceLock<Option<(&'static AnyClass, &'static AnyClass)>> = OnceLock::new();
        *CLASSES.get_or_init(|| {
            // SAFETY: Apple platform binary in the dyld shared cache; dlopen by path.
            let handle = unsafe {
                libc::dlopen(c"/System/Library/PrivateFrameworks/MenuBarClientCore.framework/MenuBarClientCore".as_ptr(), libc::RTLD_LAZY)
            };
            if handle.is_null() {
                return None;
            }
            Some((AnyClass::get(c"MBAssessmentModeConfiguration")?, AnyClass::get(c"MBAssessmentModeAssertion")?))
        })
    }

    pub fn supported() -> bool {
        macos_major() >= 27 && classes().is_some()
    }

    /// Hides every menu bar item that is not allow-listed. Main thread only.
    pub fn activate(system_items: &[i32], bundle_ids: &[String]) -> Result<(), String> {
        let (config_cls, assertion_cls) = classes().ok_or("the macOS menu bar framework is not available")?;
        deactivate();
        let init = sel!(initWithAllowedSystemItems:allowedBundleIdentifiers:);
        let activate = sel!(activateWithConfiguration:completionHandler:);
        // SAFETY: private API; selectors are checked first so a missing one is an error, not a crash.
        unsafe {
            let has_init: bool = msg_send![config_cls, instancesRespondToSelector: init];
            let has_activate: bool = msg_send![assertion_cls, instancesRespondToSelector: activate];
            if !has_init || !has_activate {
                return Err("this macOS version does not offer the menu bar assessment API".into());
            }
            let items: Vec<Retained<NSNumber>> = system_items.iter().map(|i| NSNumber::new_i32(*i)).collect();
            let ids: Vec<Retained<NSString>> = bundle_ids.iter().map(|s| NSString::from_str(s)).collect();
            let (items, ids) = (NSArray::from_retained_slice(&items), NSArray::from_retained_slice(&ids));
            let config: Option<Retained<AnyObject>> =
                msg_send![msg_send![config_cls, alloc], initWithAllowedSystemItems: &*items, allowedBundleIdentifiers: &*ids];
            let config = config.ok_or("could not create the menu bar configuration")?;
            let assertion: Retained<AnyObject> = msg_send![msg_send![assertion_cls, alloc], init];
            let done = RcBlock::new(|err: *mut NSError| {
                if !err.is_null() {
                    eprintln!("barwatch: menu bar assertion failed to activate");
                    super::log("assertion callback: FAILED");
                    ACTIVE.store(false, Relaxed);
                } else {
                    if std::env::var_os("BARWATCH_DEBUG").is_some() {
                        eprintln!("barwatch: menu bar assertion active");
                    }
                    super::log("assertion callback: ok");
                }
            });
            let _: () = msg_send![&*assertion, activateWithConfiguration: &*config, completionHandler: &*done];
            ASSERTION.with(|a| *a.borrow_mut() = Some(assertion));
        }
        ACTIVE.store(true, Relaxed);
        Ok(())
    }

    /// Brings every icon back. Main thread only. Safe to call when nothing is hidden.
    pub fn deactivate() {
        ASSERTION.with(|a| {
            if let Some(assertion) = a.borrow_mut().take() {
                // SAFETY: selector checked; `invalidate` takes no arguments.
                unsafe {
                    let invalidate = sel!(invalidate);
                    let ok: bool = msg_send![&*assertion, respondsToSelector: invalidate];
                    if ok {
                        let _: () = msg_send![&*assertion, invalidate];
                    }
                }
            }
        });
        ACTIVE.store(false, Relaxed);
    }

    /// Running apps that can own a menu bar item, for the "keep visible" list. `icons` also
    /// renders each app's icon (main thread only).
    pub fn running_apps(icons: bool) -> Vec<AppInfo> {
        let mut out: Vec<AppInfo> = vec![];
        for app in NSWorkspace::sharedWorkspace().runningApplications().iter() {
            if app.activationPolicy() == NSApplicationActivationPolicy::Prohibited {
                continue;
            }
            let (Some(id), Some(name)) = (app.bundleIdentifier(), app.localizedName()) else { continue };
            let id = id.to_string();
            let regular = app.activationPolicy() == NSApplicationActivationPolicy::Regular;
            if id == OWN_ID || id == SYSTEM_UI_SERVER || !listed(&id, regular) || out.iter().any(|a| a.id == id) {
                continue;
            }
            let icon = icons
                .then(|| {
                    // SAFETY: `icon` is a documented NSRunningApplication getter returning an NSImage or nil.
                    let img: *mut AnyObject = unsafe { msg_send![&*app, icon] };
                    // SAFETY: non-null NSImage owned by the running application object.
                    (!img.is_null()).then(|| crate::widget::icon_png(unsafe { &*img }, 32)).flatten()
                })
                .flatten()
                .map(|png| format!("data:image/png;base64,{}", base64(&png)));
            out.push(AppInfo { id, name: name.to_string(), icon });
        }
        out.sort_by_key(|a| a.name.to_lowercase());
        out.insert(0, AppInfo { id: SYSTEM_UI_SERVER.into(), name: "System extras (Siri, Time Machine, VPN…)".into(), icon: None });
        out
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;
    pub fn is_active() -> bool {
        false
    }
    pub fn supported() -> bool {
        false
    }
    pub fn activate(_: &[i32], _: &[String]) -> Result<(), String> {
        Err("hiding menu bar icons is only available on macOS".into())
    }
    pub fn deactivate() {}
    pub fn running_apps(_: bool) -> Vec<AppInfo> {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn apple_helpers_are_not_listed() {
        assert!(!listed("com.apple.loginwindow", false));
        assert!(listed("com.apple.Safari", true));
        assert!(listed("com.anthropic.claudefordesktop", false));
    }

    #[test]
    fn major_version() {
        assert_eq!(parse_major("27.2.1"), 27);
        assert_eq!(parse_major("26"), 26);
        assert_eq!(parse_major("garbage"), 0);
    }

    #[test]
    fn allowlist_per_mode() {
        let cfg = HideSettings {
            visible: vec!["com.vis".into(), OWN_ID.into()],
            always_hidden: vec!["com.secret".into()],
            system_items: vec![2, 8],
            ..Default::default()
        };
        let running: Vec<String> = ["com.vis", "com.other", "com.secret"].iter().map(|s| s.to_string()).collect();
        let (items, hidden) = allowlist(&cfg, OWN_ID, Mode::Hidden, &running);
        assert_eq!(items, vec![2, 8]);
        assert_eq!(hidden, vec![OWN_ID.to_string(), "com.vis".to_string()]);
        let (_, revealed) = allowlist(&cfg, OWN_ID, Mode::Revealed, &running);
        assert_eq!(revealed, vec![OWN_ID.to_string(), "com.vis".to_string(), "com.other".to_string()]);
    }

    #[test]
    fn mode_roundtrip() {
        set_mode(Mode::Revealed);
        assert_eq!(mode(), Mode::Revealed);
        deactivate();
        assert_eq!(mode(), Mode::All);
    }
}
