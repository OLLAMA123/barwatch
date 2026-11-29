//! Lid (clamshell) state and events, and external displays. macOS only.
//!
//! Event driven like Lidkill's `lid-events`: one idle thread blocked in its run loop, woken by
//! IOKit only when the lid opens or closes. Nothing polls.

use core_foundation::{
    base::{kCFAllocatorDefault, CFType, TCFType},
    boolean::CFBoolean,
    dictionary::CFDictionaryRef,
    runloop::{kCFRunLoopDefaultMode, CFRunLoop, CFRunLoopSource},
    string::CFString,
};
use io_kit_sys::{
    keys::kIOGeneralInterest, types::io_service_t, IONotificationPortCreate, IONotificationPortGetRunLoopSource, IOObjectRelease,
    IORegistryEntryCreateCFProperty, IOServiceAddInterestNotification, IOServiceGetMatchingService, IOServiceMatching,
};
use std::{ffi::c_void, sync::OnceLock, thread};

/// `iokit_family_msg(sub_iokit_powermanagement, 0x100)`: `kIOPMMessageClamshellStateChange`.
const CLAMSHELL_STATE_CHANGE: u32 = 0xe003_4100;
/// `kClamshellStateBit`: set while the lid is closed.
const CLAMSHELL_CLOSED: usize = 1;

type Handler = Box<dyn Fn(bool) + Send + Sync>;
static HANDLER: OnceLock<Handler> = OnceLock::new();

fn root_domain() -> io_service_t {
    // SAFETY: `IOServiceGetMatchingService` consumes the matching dictionary; 0 = default port.
    unsafe { IOServiceGetMatchingService(0, IOServiceMatching(c"IOPMrootDomain".as_ptr()) as CFDictionaryRef) }
}

/// Whether the lid is closed right now; `None` on Macs without a lid.
pub fn closed() -> Option<bool> {
    let domain = root_domain();
    if domain == 0 {
        return None;
    }
    let key = CFString::from_static_string("AppleClamshellState");
    // SAFETY: the property is adopted under the create rule and the service is released.
    unsafe {
        let v = IORegistryEntryCreateCFProperty(domain, key.as_concrete_TypeRef(), kCFAllocatorDefault, 0);
        IOObjectRelease(domain);
        if v.is_null() {
            return None;
        }
        CFType::wrap_under_create_rule(v).downcast::<CFBoolean>().map(bool::from)
    }
}

/// Whether this Mac has a lid at all (asked once).
pub fn has_lid() -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| closed().is_some())
}

unsafe extern "C" fn on_interest(_: *mut c_void, _: io_service_t, msg: u32, arg: *mut c_void) {
    if msg == CLAMSHELL_STATE_CHANGE {
        if let Some(h) = HANDLER.get() {
            h(arg as usize & CLAMSHELL_CLOSED != 0);
        }
    }
}

/// Calls `f(closed)` on every lid change, on a dedicated thread. Only the first call installs a
/// handler; later calls do nothing.
pub fn watch(f: impl Fn(bool) + Send + Sync + 'static) {
    if HANDLER.set(Box::new(f)).is_err() {
        return;
    }
    let spawned = thread::Builder::new().name("bw-lid".into()).stack_size(256 << 10).spawn(|| {
        let domain = root_domain();
        if domain == 0 {
            return;
        }
        // SAFETY: plain IOKit/CoreFoundation calls. The port, the notification and the service
        // live as long as the process, so nothing is released.
        unsafe {
            let port = IONotificationPortCreate(0);
            let mut note = 0;
            if port.is_null()
                || IOServiceAddInterestNotification(port, domain, kIOGeneralInterest, on_interest, std::ptr::null_mut(), &mut note) != 0
            {
                return;
            }
            let source = CFRunLoopSource::wrap_under_get_rule(IONotificationPortGetRunLoopSource(port));
            CFRunLoop::get_current().add_source(&source, kCFRunLoopDefaultMode);
        }
        CFRunLoop::run_current();
    });
    if let Err(e) = spawned {
        eprintln!("barwatch: lid watcher: {e}");
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetOnlineDisplayList(max: u32, ids: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayIsBuiltin(id: u32) -> u32;
}

/// Connected displays other than the built-in one (mirrored ones included).
pub fn external_displays() -> usize {
    let (mut ids, mut n) = ([0u32; 16], 0u32);
    // SAFETY: the buffer holds 16 ids and CoreGraphics writes at most `max` of them.
    unsafe {
        if CGGetOnlineDisplayList(16, ids.as_mut_ptr(), &mut n) != 0 {
            return 0;
        }
        ids[..(n as usize).min(16)].iter().filter(|&&id| CGDisplayIsBuiltin(id) == 0).count()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lid_and_displays_answer() {
        // Any Mac answers without crashing; a laptop also reports its lid.
        let _ = super::closed();
        assert!(super::external_displays() <= 16);
    }
}
