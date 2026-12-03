//! Pointer rules for the hide feature (Dimble's hover reveal and "hide again when I click
//! elsewhere"). A global mouse monitor tells us when the pointer rests in the menu bar's right
//! part or a click lands below the bar. It only exists while a pointer option is on, and only
//! follows mouse moves for hover reveal: a move monitor wakes the process on every move.

/// A screen in global coordinates (origin bottom left) plus its menu bar height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub bar_h: f64,
}

/// Right part of the menu bar, where the status items live: the hover trigger.
pub fn in_trigger_zone(p: (f64, f64), z: &Zone, right_frac: f64) -> bool {
    p.1 >= z.y + z.h - z.bar_h && p.1 <= z.y + z.h && p.0 >= z.x + z.w * (1.0 - right_frac) && p.0 <= z.x + z.w
}

/// Anywhere on the screen clearly below the menu bar.
pub fn below_bar(p: (f64, f64), z: &Zone) -> bool {
    p.0 >= z.x && p.0 <= z.x + z.w && p.1 >= z.y && p.1 < z.y + z.h - z.bar_h - 4.0
}

/// Inside the menu bar of one of the screens.
pub fn in_bar(p: (f64, f64), z: &Zone) -> bool {
    p.0 >= z.x && p.0 <= z.x + z.w && p.1 >= z.y + z.h - z.bar_h && p.1 <= z.y + z.h
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Event {
    Entered,
    Left,
    /// Click below the menu bar, in Quartz coordinates (origin top left of the main display).
    ClickAway(f64, f64),
    /// Middle button pressed in the menu bar.
    MiddleClick,
    /// Left click in the menu bar, in Quartz coordinates (origin top left of the main display).
    BarClick(f64, f64),
}

/// Whether a click at Quartz point `p` landed on an ordinary window or the desktop. Clicks in a
/// menu, a menu bar app's popover or panel (any raised window level) are not "clicking away":
/// hiding then would pull the icon out from under the menu you are using.
pub fn plain_click(p: (f64, f64), windows: &[(i64, [f64; 4])]) -> bool {
    windows.iter().find(|(_, [x, y, w, h])| p.0 >= *x && p.0 <= x + w && p.1 >= *y && p.1 <= y + h).is_none_or(|(l, _)| *l == 0)
}

/// Whether a menu bar click at Quartz point `p` hit empty space: no status item under it, and
/// no menu opened by it (checked a moment later by the caller, as app menus open on click).
pub fn empty_space(p: (f64, f64), windows: &[(i64, [f64; 4])]) -> bool {
    const STATUS: i64 = 25; // kCGStatusWindowLevel
    const POPUP_MENU: i64 = 101; // kCGPopUpMenuWindowLevel
    let on_item = windows.iter().any(|(l, [x, y, w, h])| *l == STATUS && p.0 >= *x && p.0 <= x + w && p.1 >= *y && p.1 <= y + h);
    !on_item && !windows.iter().any(|(l, _)| *l == POPUP_MENU)
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use block2::RcBlock;
    use objc2::{rc::Retained, runtime::AnyObject};
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventType, NSScreen};
    use objc2_foundation::MainThreadMarker;
    use std::{
        cell::{Cell, RefCell},
        ptr::NonNull,
        time::{Duration, Instant},
    };

    use core_foundation::{
        array::{CFArray, CFArrayRef},
        base::{CFType, TCFType},
        dictionary::CFDictionary,
        number::CFNumber,
        string::CFString,
    };

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CFArrayRef;
    }

    /// (layer, [x, y, w, h]) of every on-screen window. Needs no Screen Recording permission:
    /// only layers and bounds are read, never titles.
    pub fn windows() -> Vec<(i64, [f64; 4])> {
        // kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements
        // SAFETY: documented CoreGraphics call; the array is adopted under the create rule.
        let raw = unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) };
        if raw.is_null() {
            return vec![];
        }
        let list: CFArray<CFDictionary<CFString, CFType>> = unsafe { CFArray::wrap_under_create_rule(raw) };
        let num =
            |d: &CFDictionary<CFString, CFType>, k: &'static str| d.find(CFString::from_static_string(k))?.downcast::<CFNumber>()?.to_f64();
        list.iter()
            .filter_map(|d| {
                let layer = num(&d, "kCGWindowLayer")? as i64;
                let b = d.find(CFString::from_static_string("kCGWindowBounds"))?.downcast::<CFDictionary>()?;
                // SAFETY: re-typing a dictionary we just proved is one; the get rule retains it.
                let b = unsafe { CFDictionary::<CFString, CFType>::wrap_under_get_rule(b.as_concrete_TypeRef()) };
                Some((layer, [num(&b, "X")?, num(&b, "Y")?, num(&b, "Width")?, num(&b, "Height")?]))
            })
            .collect()
    }

    thread_local! {
        static MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
        static ZONES: RefCell<Option<(Instant, Vec<Zone>)>> = const { RefCell::new(None) };
        static INSIDE: Cell<bool> = const { Cell::new(false) };
    }

    fn zones(mtm: MainThreadMarker) -> Vec<Zone> {
        ZONES.with(|z| {
            let mut z = z.borrow_mut();
            // Screens rarely change; reading them on every mouse move would be wasteful.
            if z.as_ref().is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(3)) {
                let list = NSScreen::screens(mtm)
                    .iter()
                    .map(|s| {
                        let (f, v) = (s.frame(), s.visibleFrame());
                        let bar = f.origin.y + f.size.height - (v.origin.y + v.size.height);
                        Zone {
                            x: f.origin.x,
                            y: f.origin.y,
                            w: f.size.width,
                            h: f.size.height,
                            bar_h: if bar >= 20.0 { bar } else { 24.0 },
                        }
                    })
                    .collect();
                *z = Some((Instant::now(), list));
            }
            z.as_ref().map(|(_, l)| l.clone()).unwrap_or_default()
        })
    }

    /// Main thread only. Replaces a previous monitor.
    /// `moves`: also follow the pointer (hover reveal). Without it only clicks wake the process.
    pub fn install(moves: bool, on_event: impl Fn(Event) + 'static) -> bool {
        let Some(mtm) = MainThreadMarker::new() else { return false };
        uninstall();
        INSIDE.with(|i| i.set(false));
        let block = RcBlock::new(move |e: NonNull<NSEvent>| {
            // SAFETY: AppKit hands us a live event for the duration of the callback.
            let ev = unsafe { e.as_ref() };
            let p = NSEvent::mouseLocation();
            let (zs, p) = (zones(mtm), (p.x, p.y));
            let kind = ev.r#type();
            if kind == NSEventType::MouseMoved {
                let inside = zs.iter().any(|z| in_trigger_zone(p, z, 0.45));
                if INSIDE.with(|i| i.replace(inside)) != inside {
                    on_event(if inside { Event::Entered } else { Event::Left });
                }
            } else if zs.iter().any(|z| in_bar(p, z)) {
                if kind == NSEventType::OtherMouseDown && ev.buttonNumber() == 2 {
                    on_event(Event::MiddleClick);
                } else if kind == NSEventType::LeftMouseDown {
                    // Quartz y grows downwards from the top of the main display.
                    let main_h = zs.iter().find(|z| z.x == 0.0 && z.y == 0.0).map_or(0.0, |z| z.h);
                    on_event(Event::BarClick(p.0, main_h - p.1));
                }
            } else if kind != NSEventType::OtherMouseDown && zs.iter().any(|z| below_bar(p, z)) {
                let main_h = zs.iter().find(|z| z.x == 0.0 && z.y == 0.0).map_or(0.0, |z| z.h);
                on_event(Event::ClickAway(p.0, main_h - p.1));
            }
        });
        let mut mask = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
        if moves {
            mask |= NSEventMask::MouseMoved;
        }
        let monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &block);
        let ok = monitor.is_some();
        MONITOR.with(|m| *m.borrow_mut() = monitor);
        ok
    }

    pub fn uninstall() {
        MONITOR.with(|m| {
            if let Some(monitor) = m.borrow_mut().take() {
                // SAFETY: `monitor` came from addGlobalMonitorForEventsMatchingMask.
                unsafe { NSEvent::removeMonitor(&monitor) };
            }
        });
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;
    pub fn install(_: bool, _: impl Fn(Event) + 'static) -> bool {
        false
    }
    pub fn uninstall() {}
    pub fn windows() -> Vec<(i64, [f64; 4])> {
        vec![]
    }
}

pub use imp::{install, uninstall, windows};

#[cfg(test)]
mod tests {
    use super::*;

    const Z: Zone = Zone { x: 0.0, y: 0.0, w: 1000.0, h: 800.0, bar_h: 30.0 };

    #[test]
    fn trigger_zone_is_the_right_part_of_the_bar() {
        assert!(in_trigger_zone((900.0, 790.0), &Z, 0.45));
        assert!(!in_trigger_zone((100.0, 790.0), &Z, 0.45), "app menus on the left do not trigger");
        assert!(!in_trigger_zone((900.0, 700.0), &Z, 0.45), "below the bar does not trigger");
    }

    #[test]
    fn empty_space_means_no_item_and_no_menu() {
        let item = (25, [900.0, 0.0, 30.0, 24.0]);
        assert!(empty_space((700.0, 10.0), &[item]));
        assert!(!empty_space((910.0, 10.0), &[item]), "on a status item");
        assert!(!empty_space((700.0, 10.0), &[item, (101, [0.0, 24.0, 200.0, 300.0])]), "a menu opened");
        assert!(in_bar((500.0, 790.0), &Z) && !in_bar((500.0, 700.0), &Z));
    }

    #[test]
    fn only_clicks_on_plain_windows_hide_again() {
        let popover = (101, [800.0, 24.0, 300.0, 400.0]);
        let doc = (0, [0.0, 24.0, 1000.0, 700.0]);
        assert!(!plain_click((900.0, 100.0), &[popover, doc]), "inside a menu bar app's popover");
        assert!(plain_click((100.0, 100.0), &[popover, doc]), "on a document window");
        assert!(plain_click((100.0, 100.0), &[]), "on the desktop");
    }

    #[test]
    fn clicks_below_the_bar_are_click_aways() {
        assert!(below_bar((500.0, 300.0), &Z));
        assert!(!below_bar((500.0, 790.0), &Z), "clicking the bar itself is not a click away");
        assert!(!below_bar((500.0, 768.0), &Z), "small margin under the bar");
        assert!(!below_bar((1500.0, 300.0), &Z), "other screens are ignored");
    }
}
