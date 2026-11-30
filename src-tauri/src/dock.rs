//! Match the running app's Dock icon to the macOS appearance.
use objc2::{define_class, msg_send, rc::Retained, runtime::AnyObject, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSImage};
use objc2_foundation::{NSArray, NSData, NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration, NSString};
use std::{cell::OnceCell, ffi::c_void, ptr};

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "BarwatchDockAppearanceObserver"]
    #[thread_kind = MainThreadOnly]
    struct DockAppearanceObserver;

    impl DockAppearanceObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn appearance_changed(&self, _: *const NSString, _: *const AnyObject, _: *const AnyObject, _: *mut c_void) {
            update_icon(self.mtm());
        }
    }
);

thread_local! {
    static OBSERVER: OnceCell<Retained<DockAppearanceObserver>> = const { OnceCell::new() };
}

fn update_icon(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: AppKit defines both constants as immutable appearance names.
    let dark = unsafe {
        let choices = NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]);
        app.effectiveAppearance().bestMatchFromAppearancesWithNames(&choices).as_deref() == Some(NSAppearanceNameDarkAqua)
    };
    let png: &[u8] = if dark { include_bytes!("../icons/icon.png") } else { include_bytes!("../icons/dock-light.png") };
    if let Some(icon) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png)) {
        // SAFETY: the Dock icon is set on the main thread using a valid NSImage.
        unsafe { app.setApplicationIconImage(Some(&icon)) };
    }
}

pub fn watch() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    OBSERVER.with(|observer| {
        observer.get_or_init(|| {
            let this = DockAppearanceObserver::alloc(mtm).set_ivars(());
            // SAFETY: NSObject's designated initializer receives the freshly allocated observer.
            let this: Retained<DockAppearanceObserver> = unsafe { msg_send![super(this), init] };
            let app = NSApplication::sharedApplication(mtm);
            // SAFETY: the observer is retained for the main thread's lifetime and implements this KVO callback.
            unsafe {
                app.addObserver_forKeyPath_options_context(
                    &this,
                    &NSString::from_str("effectiveAppearance"),
                    NSKeyValueObservingOptions::Initial,
                    ptr::null_mut(),
                );
            }
            this
        });
    });
}
