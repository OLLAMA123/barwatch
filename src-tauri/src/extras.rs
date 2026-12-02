//! Dimble's built-in menu bar extras: app launchers, Shortcut buttons, AirDrop and lock screen.
//! macOS only.

use objc2::{msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::NSString;
use std::{ffi::c_void, process::Command};

/// Runs a program without waiting for it.
fn spawn(cmd: &str, args: &[&str]) {
    let _ = Command::new(cmd).args(args).spawn().map(|mut c| std::thread::spawn(move || c.wait()));
}

/// Opens (or brings forward) the app with this bundle id.
pub fn open_app(bundle: &str) {
    spawn("/usr/bin/open", &["-b", bundle]);
}

/// Runs a Shortcut from the Shortcuts app by name.
pub fn run_shortcut(name: &str) {
    spawn("/usr/bin/shortcuts", &["run", name]);
}

pub fn airdrop() {
    spawn("/usr/bin/open", &["/System/Library/CoreServices/Finder.app/Contents/Applications/AirDrop.app"]);
}

/// Locks the screen at once, like ⌃⌘Q.
pub fn lock_screen() {
    type F = unsafe extern "C" fn() -> i32;
    let path = c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login";
    // SAFETY: dlopen of a system framework and a lookup by name; called only when found.
    unsafe {
        let h = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY);
        let f = if h.is_null() { std::ptr::null_mut() } else { libc::dlsym(h, c"SACLockScreenImmediate".as_ptr()) };
        if f.is_null() {
            spawn("/usr/bin/pmset", &["displaysleepnow"]);
        } else {
            std::mem::transmute::<*mut c_void, F>(f)();
        }
    }
}

/// The app's name and icon (PNG, `px` square) for a bundle id, if it is installed.
pub fn app_icon(bundle: &str, px: usize) -> Option<(String, Vec<u8>)> {
    // SAFETY: documented NSWorkspace / NSURL messages on live objects.
    unsafe {
        let ws = NSWorkspace::sharedWorkspace();
        let url: Option<Retained<AnyObject>> = msg_send![&ws, URLForApplicationWithBundleIdentifier: &*NSString::from_str(bundle)];
        let url = url?;
        let path: Option<Retained<NSString>> = msg_send![&url, path];
        let path = path?;
        let icon: Retained<AnyObject> = msg_send![&ws, iconForFile: &*path];
        let name = path.to_string().rsplit('/').next().unwrap_or(bundle).trim_end_matches(".app").to_string();
        Some((name, crate::widget::icon_png(&icon, px)?))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_devices_and_icons() {
        let finder = super::app_icon("com.apple.finder", 32).expect("Finder is always installed");
        assert_eq!(finder.0, "Finder");
        assert!(finder.1.starts_with(b"\x89PNG"));
        assert!(super::app_icon("invalid.bundle.nothing", 32).is_none());
    }
}
