//! Wi-Fi details from CoreWLAN (Stats shows the same): radio state, signal, noise, link speed,
//! channel, band and, once Location Services allow it, the network name. macOS only.

use serde::Serialize;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Wifi {
    /// The radio is switched on.
    pub on: bool,
    /// `None` until Location Services are granted to this app (see `name_access`).
    pub ssid: Option<String>,
    /// Received signal strength in dBm (about -30 great, -90 unusable); 0 when not connected.
    pub rssi: i32,
    pub noise: i32,
    /// Link speed in Mbit/s.
    pub tx_rate: f64,
    pub channel: u32,
    /// 2, 5 or 6 (GHz); 0 when unknown.
    pub band: u8,
    /// Can the network name be read: `allowed`, `ask` (not decided yet), `denied`, or `off`
    /// (Location Services switched off for the whole Mac). Empty while the name is known.
    pub name_access: &'static str,
}

impl Wifi {
    pub fn connected(&self) -> bool {
        self.on && self.rssi != 0
    }

    /// 0..=4 bars from the signal strength.
    pub fn bars(&self) -> u8 {
        if !self.connected() {
            return 0;
        }
        match self.rssi {
            r if r >= -55 => 4,
            r if r >= -65 => 3,
            r if r >= -75 => 2,
            r if r >= -85 => 1,
            _ => 0,
        }
    }
}

/// `None` only when this Mac has no Wi-Fi hardware.
#[cfg(target_os = "macos")]
pub fn read() -> Option<Wifi> {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2_core_wlan::{CWChannelBand, CWInterface, CWWiFiClient};
    use std::cell::RefCell;
    thread_local! {
        // One interface object per thread: asking the client for a new one on every read left
        // XPC request objects behind each time.
        static IFACE: RefCell<Option<Retained<CWInterface>>> = const { RefCell::new(None) };
    }
    // Every CoreWLAN getter is an XPC round trip that autoreleases its request objects. The
    // sampler thread has no run loop, so without this pool they were never freed.
    autoreleasepool(|_| {
        IFACE.with(|cell| {
            let mut cell = cell.borrow_mut();
            // SAFETY: plain property reads on CoreWLAN objects.
            unsafe {
                if cell.is_none() {
                    *cell = CWWiFiClient::sharedWiFiClient().interface();
                }
                let iface = cell.as_ref()?;
                if !iface.powerOn() {
                    return Some(Wifi::default());
                }
                let rssi = iface.rssiValue() as i32;
                // rssi 0 means "not associated".
                if rssi == 0 {
                    return Some(Wifi { on: true, ..Wifi::default() });
                }
                let ch = iface.wlanChannel();
                let ssid = iface.ssid().map(|s| s.to_string());
                let name_access = if ssid.is_some() { "" } else { location::status() };
                Some(Wifi {
                    on: true,
                    ssid,
                    rssi,
                    noise: iface.noiseMeasurement() as i32,
                    tx_rate: iface.transmitRate(),
                    channel: ch.as_ref().map_or(0, |c| c.channelNumber() as u32),
                    band: match ch.map(|c| c.channelBand()) {
                        Some(CWChannelBand::Band2GHz) => 2,
                        Some(CWChannelBand::Band5GHz) => 5,
                        Some(CWChannelBand::Band6GHz) => 6,
                        _ => 0,
                    },
                    name_access,
                })
            }
        })
    })
}

#[cfg(not(target_os = "macos"))]
pub fn read() -> Option<Wifi> {
    None
}

/// macOS only tells apps the Wi-Fi network name when Location Services allow it, and an app
/// only shows up in that list after it asked once.
#[cfg(target_os = "macos")]
pub mod location {
    use objc2::{
        msg_send,
        runtime::{AnyClass, AnyObject, Bool},
    };
    use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};

    #[link(name = "CoreLocation", kind = "framework")]
    extern "C" {}

    /// Privacy & Security › Location Services.
    pub const SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices";

    fn class() -> Option<&'static AnyClass> {
        AnyClass::get(c"CLLocationManager")
    }

    /// `allowed`, `ask`, `denied` or `off`. Not on the main thread: CoreLocation warns that
    /// `locationServicesEnabled` can stall it.
    pub fn status() -> &'static str {
        let Some(cls) = class() else { return "off" };
        // SAFETY: documented CLLocationManager class methods without arguments.
        let (enabled, st): (Bool, i32) = unsafe { (msg_send![cls, locationServicesEnabled], msg_send![cls, authorizationStatus]) };
        if !enabled.as_bool() {
            return "off";
        }
        match st {
            0 => "ask",
            3 | 4 => "allowed",
            _ => "denied",
        }
    }

    /// Shows the system's permission prompt (main thread). The manager has to outlive the
    /// prompt, so the one we make is kept for the life of the process.
    pub fn request() {
        static MGR: AtomicPtr<AnyObject> = AtomicPtr::new(std::ptr::null_mut());
        let Some(cls) = class() else { return };
        // SAFETY: main thread; `new` returns a +1 object that is deliberately never released;
        // requestWhenInUseAuthorization is a documented instance method (macOS 10.15+).
        unsafe {
            let mut m = MGR.load(Relaxed);
            if m.is_null() {
                m = msg_send![cls, new];
                MGR.store(m, Relaxed);
            }
            if !m.is_null() {
                let _: () = msg_send![m, requestWhenInUseAuthorization];
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub mod location {
    pub const SETTINGS_URL: &str = "";
    pub fn status() -> &'static str {
        "off"
    }
    pub fn request() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_bars() {
        let w = |rssi| Wifi { on: true, rssi, ..Default::default() };
        assert_eq!(w(-40).bars(), 4);
        assert_eq!(w(-60).bars(), 3);
        assert_eq!(w(-70).bars(), 2);
        assert_eq!(w(-80).bars(), 1);
        assert_eq!(w(-95).bars(), 0);
        // on but not connected, and off
        assert_eq!(w(0).bars(), 0);
        assert_eq!(Wifi::default().bars(), 0);
    }
}
