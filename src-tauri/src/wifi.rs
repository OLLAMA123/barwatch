//! Wi-Fi details from CoreWLAN (Stats shows the same): signal, noise, link speed, channel
//! and, when Location Services allow it, the network name. macOS only.

use serde::Serialize;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Wifi {
    /// `None` until Location Services are granted to this app.
    pub ssid: Option<String>,
    /// Received signal strength in dBm (about -30 great, -90 unusable).
    pub rssi: i32,
    pub noise: i32,
    /// Link speed in Mbit/s.
    pub tx_rate: f64,
    pub channel: u32,
}

impl Wifi {
    /// 0..=4 bars from the signal strength.
    pub fn bars(&self) -> u8 {
        match self.rssi {
            r if r >= -55 => 4,
            r if r >= -65 => 3,
            r if r >= -75 => 2,
            r if r >= -85 => 1,
            _ => 0,
        }
    }
}

#[cfg(target_os = "macos")]
pub fn read() -> Option<Wifi> {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2_core_wlan::{CWInterface, CWWiFiClient};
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
                    return None;
                }
                let rssi = iface.rssiValue() as i32;
                // rssi 0 means "not associated".
                (rssi != 0).then(|| Wifi {
                    ssid: iface.ssid().map(|s| s.to_string()),
                    rssi,
                    noise: iface.noiseMeasurement() as i32,
                    tx_rate: iface.transmitRate(),
                    channel: iface.wlanChannel().map_or(0, |c| c.channelNumber() as u32),
                })
            }
        })
    })
}

#[cfg(not(target_os = "macos"))]
pub fn read() -> Option<Wifi> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_bars() {
        let w = |rssi| Wifi { rssi, ..Default::default() };
        assert_eq!(w(-40).bars(), 4);
        assert_eq!(w(-60).bars(), 3);
        assert_eq!(w(-70).bars(), 2);
        assert_eq!(w(-80).bars(), 1);
        assert_eq!(w(-95).bars(), 0);
    }
}
