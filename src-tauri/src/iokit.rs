//! Tiny IORegistry reader for what sysinfo does not cover: battery details and the
//! battery level of Bluetooth HID devices. macOS only.

use core_foundation::{
    base::{kCFAllocatorDefault, CFType, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::CFString,
};
use io_kit_sys::{
    types::io_registry_entry_t, IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty, IOServiceGetMatchingServices,
    IOServiceMatching,
};
use serde::Serialize;
use std::ffi::CStr;

/// One registry entry's properties, or a dictionary nested in one.
pub enum Props {
    Dict(CFDictionary<CFString, CFType>),
    Entry(io_registry_entry_t),
}

impl Props {
    /// Reading a key from the entry costs about 5 us; copying the whole property table (what
    /// `IORegistryEntryCreateCFProperties` does) costs 300 us for a battery and we read 15 keys.
    fn get(&self, key: &'static str) -> Option<CFType> {
        let key = CFString::from_static_string(key);
        match self {
            Props::Dict(d) => d.find(key).map(|v| v.clone()),
            Props::Entry(svc) => {
                // SAFETY: `svc` is a live registry entry; a non-null result follows the create rule.
                let v = unsafe { IORegistryEntryCreateCFProperty(*svc, key.as_concrete_TypeRef(), kCFAllocatorDefault, 0) };
                // SAFETY: just checked non-null.
                (!v.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(v) })
            }
        }
    }
    pub fn int(&self, key: &'static str) -> Option<i64> {
        self.get(key)?.downcast::<CFNumber>()?.to_i64()
    }
    pub fn flag(&self, key: &'static str) -> Option<bool> {
        self.get(key)?.downcast::<CFBoolean>().map(bool::from)
    }
    pub fn dict(&self, key: &'static str) -> Option<Props> {
        let d = self.get(key)?.downcast::<CFDictionary>()?;
        // SAFETY: re-typing a dictionary we just proved is one; the get rule retains it.
        Some(Props::Dict(unsafe { CFDictionary::<CFString, CFType>::wrap_under_get_rule(d.as_concrete_TypeRef()) }))
    }
    pub fn text(&self, key: &'static str) -> Option<String> {
        self.get(key)?.downcast::<CFString>().map(|s| s.to_string())
    }
}

/// Calls `f` with every registry entry of IOKit class `class`.
pub fn for_each(class: &CStr, mut f: impl FnMut(&Props)) {
    // SAFETY: plain IOKit calls; every object we obtain is released.
    unsafe {
        let matching = IOServiceMatching(class.as_ptr());
        if matching.is_null() {
            return;
        }
        let mut iter = 0;
        // Consumes the `matching` reference. 0 = default main port.
        if IOServiceGetMatchingServices(0, matching as CFDictionaryRef, &mut iter) != 0 {
            return;
        }
        loop {
            let svc = IOIteratorNext(iter);
            if svc == 0 {
                break;
            }
            f(&Props::Entry(svc));
            IOObjectRelease(svc);
        }
        IOObjectRelease(iter);
    }
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Battery {
    pub percent: f32,
    pub charging: bool,
    pub plugged: bool,
    pub full: bool,
    pub cycles: Option<u32>,
    /// Maximum capacity vs design capacity, percent.
    pub health: Option<f32>,
    pub temp_c: Option<f32>,
    /// Rated wattage of the connected charger.
    pub adapter_watts: Option<u32>,
    /// Absolute power flow in watts (negative number = discharging is shown via `charging`).
    pub watts: Option<f32>,
    pub minutes: Option<u32>,
    /// Battery current, mA. Positive = charging, negative = discharging.
    pub amperage_ma: Option<i32>,
    /// Plugged in AND not supplying the system from the battery (a charge-limited Mac can be
    /// "plugged in" while it deliberately discharges back to the limit).
    pub on_ac: bool,
    /// Pack capacities in mAh, and the rated cycle life when the pack reports it.
    pub design_mah: Option<u32>,
    pub design_cycles: Option<u32>,
    /// Controller energy counters: accumulated system energy (µWh), accumulated input power,
    /// and the batch count that says how much time those deltas cover.
    pub acc_energy: Option<u64>,
    pub acc_power: Option<u64>,
    pub acc_count: Option<u64>,
    /// Instantaneous system power in, mW.
    pub sys_mw: Option<u64>,
}

fn parse_battery(p: &Props) -> Option<Battery> {
    let cur = p.int("CurrentCapacity")?;
    let max = p.int("MaxCapacity").filter(|m| *m > 0).unwrap_or(100);
    // Capacities live in the nested `BatteryData` dictionary on Apple Silicon.
    let data = p.dict("BatteryData");
    let cap = |key: &'static str| data.as_ref().and_then(|d| d.int(key)).or_else(|| p.int(key)).filter(|v| *v > 0);
    let design = cap("DesignCapacity");
    let raw_max = cap("NominalChargeCapacity").or_else(|| cap("AppleRawMaxCapacity"));
    let minutes = p.int("TimeRemaining").filter(|m| (0..65535).contains(m)).map(|m| m as u32);
    let ma = p.int("InstantAmperage").filter(|v| *v != 0).or_else(|| p.int("Amperage")).unwrap_or(0) as i32;
    let watts = match (p.int("Voltage"), p.int("Amperage")) {
        (Some(mv), Some(ma)) => Some((mv as f64 * ma as f64 / 1e6).abs() as f32),
        _ => None,
    };
    let tele = p.dict("PowerTelemetryData");
    let counter = |key: &'static str| tele.as_ref().and_then(|t| t.int(key)).and_then(|v| u64::try_from(v).ok());
    let plugged = p.flag("ExternalConnected").unwrap_or(false);
    Some(Battery {
        percent: (100.0 * cur as f32 / max as f32).clamp(0.0, 100.0),
        charging: p.flag("IsCharging").unwrap_or(false),
        plugged,
        full: p.flag("FullyCharged").unwrap_or(false),
        cycles: p.int("CycleCount").and_then(|c| u32::try_from(c).ok()),
        health: match (raw_max, design) {
            (Some(r), Some(d)) => Some((100.0 * r as f32 / d as f32).clamp(0.0, 150.0)),
            _ => None,
        },
        temp_c: p.int("Temperature").map(|t| t as f32 / 100.0).filter(|t| (-20.0..120.0).contains(t)),
        watts,
        adapter_watts: p.dict("AdapterDetails").and_then(|a| a.int("Watts")).and_then(|w| u32::try_from(w).ok()).filter(|w| *w > 0),
        minutes,
        amperage_ma: Some(ma),
        on_ac: plugged && ma > -100,
        design_mah: design.and_then(|v| u32::try_from(v).ok()),
        design_cycles: p.int("DesignCycleCount9C").and_then(|v| u32::try_from(v).ok()).filter(|v| *v > 0),
        acc_energy: counter("AccumulatedSystemEnergyConsumed"),
        acc_power: counter("AccumulatedSystemPowerIn"),
        acc_count: counter("SystemPowerInAccumulatorCount"),
        sys_mw: counter("SystemPowerIn"),
    })
}

pub fn battery() -> Option<Battery> {
    let mut out = None;
    for_each(c"AppleSmartBattery", |p| {
        if out.is_none() {
            out = parse_battery(p);
        }
    });
    out
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub name: String,
    pub percent: u32,
}

/// Battery level of connected Apple/HID Bluetooth peripherals (keyboard, mouse, trackpad...).
pub fn bluetooth() -> Vec<Device> {
    let mut out: Vec<Device> = vec![];
    for_each(c"AppleDeviceManagementHIDEventService", |p| {
        let (Some(pct), Some(name)) = (p.int("BatteryPercent"), p.text("Product")) else { return };
        if (0..=100).contains(&pct) && !out.iter().any(|d| d.name == name) {
            out.push(Device { name, percent: pct as u32 });
        }
    });
    out
}
