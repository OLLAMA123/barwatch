//! Pointer rules for the hide feature (Dimble's hover reveal and "hide again when I click
//! elsewhere"). A global mouse monitor tells us when the pointer rests in the menu bar's right
//! part or a click lands below the bar. It only exists while one of those two options is on,
//! because a global monitor wakes the process on every mouse move.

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

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Event {
    Entered,
    Left,
    ClickAway,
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
    pub fn install(on_event: impl Fn(Event) + 'static) -> bool {
        let Some(mtm) = MainThreadMarker::new() else { return false };
        uninstall();
        INSIDE.with(|i| i.set(false));
        let block = RcBlock::new(move |e: NonNull<NSEvent>| {
            // SAFETY: AppKit hands us a live event for the duration of the callback.
            let ev = unsafe { e.as_ref() };
            let p = NSEvent::mouseLocation();
            let (zs, p) = (zones(mtm), (p.x, p.y));
            if ev.r#type() == NSEventType::MouseMoved {
                let inside = zs.iter().any(|z| in_trigger_zone(p, z, 0.45));
                if INSIDE.with(|i| i.replace(inside)) != inside {
                    on_event(if inside { Event::Entered } else { Event::Left });
                }
            } else if zs.iter().any(|z| below_bar(p, z)) {
                on_event(Event::ClickAway);
            }
        });
        let mask = NSEventMask::MouseMoved | NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown;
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
    pub fn install(_: impl Fn(Event) + 'static) -> bool {
        false
    }
    pub fn uninstall() {}
}

pub use imp::{install, uninstall};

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
    fn clicks_below_the_bar_are_click_aways() {
        assert!(below_bar((500.0, 300.0), &Z));
        assert!(!below_bar((500.0, 790.0), &Z), "clicking the bar itself is not a click away");
        assert!(!below_bar((500.0, 768.0), &Z), "small margin under the bar");
        assert!(!below_bar((1500.0, 300.0), &Z), "other screens are ignored");
    }
}
