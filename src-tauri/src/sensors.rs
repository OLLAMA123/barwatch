//! Fans, power, voltage, current and clock speeds (Stats' Sensors and CPU frequency). macOS only.
//!
//! Two unprivileged sources, both read only while something shows them:
//! - the SMC (`AppleSMC` user client): fan speeds and the power / voltage / current rails;
//! - IOReport, the kernel's performance counters on Apple silicon: energy per block (CPU, GPU,
//!   Neural Engine, memory) and time spent in each clock state, turned into watts and an
//!   average clock by diffing two samples. Clock tables come from the `pmgr` registry entry.
//!
//! Reading writes nothing: fan control would need a root helper writing the SMC, which Stats
//! itself no longer maintains, so it is left out.

use core_foundation::{
    array::CFArray,
    base::{kCFAllocatorDefault, CFType, CFTypeRef, TCFType},
    data::CFData,
    dictionary::{CFDictionary, CFDictionaryRef, CFMutableDictionary, CFMutableDictionaryRef},
    string::{CFString, CFStringRef},
};
use io_kit_sys::{
    IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty, IOServiceClose, IOServiceGetMatchingService,
    IOServiceGetMatchingServices, IOServiceMatching, IOServiceNameMatching, IOServiceOpen,
};
use std::{collections::HashMap, ffi::c_void, ptr, time::Instant};

pub use crate::stats::{Fan, Reading, Sensors};

// ---- SMC -------------------------------------------------------------------------------------

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyInfo {
    size: u32,
    kind: u32,
    attr: u8,
}

/// `SMCKeyData_t` from the AppleSMC user client (80 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
struct KeyData {
    key: u32,
    vers: [u8; 6],
    plimit: [u32; 4],
    info: KeyInfo,
    result: u8,
    status: u8,
    data8: u8,
    data32: u32,
    bytes: [u8; 32],
}

impl Default for KeyData {
    fn default() -> Self {
        // SAFETY: plain old data, all zeroes is valid.
        unsafe { std::mem::zeroed() }
    }
}

const READ_BYTES: u8 = 5;
const READ_KEYINFO: u8 = 9;

extern "C" {
    fn IOConnectCallStructMethod(c: u32, sel: u32, i: *const c_void, isz: usize, o: *mut c_void, osz: *mut usize) -> i32;
    fn mach_task_self() -> u32;
}

fn fourcc(s: &str) -> u32 {
    s.bytes().fold(0, |a, b| a << 8 | b as u32)
}

pub struct Smc {
    conn: u32,
    info: HashMap<u32, Option<KeyInfo>>,
    /// (min, max) rpm per fan: fixed, read once.
    limits: Option<Vec<(f32, f32)>>,
}

impl Smc {
    pub fn open() -> Option<Self> {
        // SAFETY: plain IOKit calls; the service is released, the connection closed on drop.
        unsafe {
            let svc = IOServiceGetMatchingService(0, IOServiceMatching(c"AppleSMC".as_ptr()) as CFDictionaryRef);
            if svc == 0 {
                return None;
            }
            let mut conn = 0;
            let r = IOServiceOpen(svc, mach_task_self(), 0, &mut conn);
            IOObjectRelease(svc);
            (r == 0).then(|| Smc { conn, info: HashMap::new(), limits: None })
        }
    }

    fn call(&self, input: &KeyData) -> Option<KeyData> {
        let mut out = KeyData::default();
        let mut size = std::mem::size_of::<KeyData>();
        // SAFETY: both buffers are `KeyData`, the size the driver expects; selector 2 = struct call.
        let r = unsafe {
            IOConnectCallStructMethod(self.conn, 2, (input as *const KeyData).cast(), size, (&mut out as *mut KeyData).cast(), &mut size)
        };
        (r == 0 && out.result == 0).then_some(out)
    }

    /// A key's value as a number, decoded from its SMC type; `None` when the Mac lacks the key.
    pub fn read(&mut self, key: &str) -> Option<f32> {
        let k = fourcc(key);
        let info = match self.info.get(&k) {
            Some(i) => (*i)?,
            None => {
                let i = self.call(&KeyData { key: k, data8: READ_KEYINFO, ..Default::default() }).map(|o| o.info);
                self.info.insert(k, i);
                i?
            }
        };
        let o = self.call(&KeyData { key: k, info, data8: READ_BYTES, ..Default::default() })?;
        decode(info.kind, info.size, &o.bytes)
    }
}

impl Drop for Smc {
    fn drop(&mut self) {
        // SAFETY: closing the connection opened in `open`.
        unsafe { IOServiceClose(self.conn) };
    }
}

fn decode(kind: u32, size: u32, b: &[u8; 32]) -> Option<f32> {
    let be16 = u16::from_be_bytes([b[0], b[1]]);
    Some(match &kind.to_be_bytes() {
        b"flt " if size == 4 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        b"ui8 " => b[0] as f32,
        b"ui16" => be16 as f32,
        b"ui32" => u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f32,
        b"fpe2" => be16 as f32 / 4.0,
        b"sp78" => be16 as i16 as f32 / 256.0,
        b"sp87" => be16 as i16 as f32 / 128.0,
        b"sp96" => be16 as i16 as f32 / 64.0,
        b"sp5a" => be16 as f32 / 1024.0,
        b"sp4b" => be16 as f32 / 2048.0,
        b"sp3c" => be16 as f32 / 4096.0,
        b"sp1e" => be16 as f32 / 16384.0,
        b"spb4" => be16 as i16 as f32 / 16.0,
        _ => return None,
    })
    .filter(|v| v.is_finite())
}

/// SMC rails worth showing (Stats' list, minus Intel-only and duplicate keys).
const POWER: [(&str, &str); 9] = [
    ("PSTR", "System total"),
    ("PDTR", "Power adapter"),
    ("PPBR", "Battery"),
    ("PCPC", "CPU package"),
    ("PCTR", "CPU total"),
    ("PG0R", "GPU"),
    ("PMTR", "Memory"),
    ("PU1R", "Thunderbolt left"),
    ("PU2R", "Thunderbolt right"),
];
const VOLTAGE: [(&str, &str); 4] = [("VD0R", "Power adapter"), ("VP0R", "12 V rail"), ("VM0R", "Memory"), ("VG0C", "GPU")];
const CURRENT: [(&str, &str); 5] =
    [("ID0R", "Power adapter"), ("IBAC", "Battery"), ("IC0R", "CPU"), ("IU1R", "Thunderbolt left"), ("IU2R", "Thunderbolt right")];

fn rails(smc: &mut Smc, keys: &[(&str, &str)], max: f32) -> Vec<Reading> {
    keys.iter().filter_map(|(k, name)| smc.read(k).filter(|v| v.abs() > 0.001 && v.abs() < max).map(|v| (name.to_string(), v))).collect()
}

fn fans(smc: &mut Smc) -> Vec<Fan> {
    let limits = match smc.limits.take() {
        Some(l) => l,
        None => {
            let n = smc.read("FNum").unwrap_or(0.0) as usize;
            (0..n.min(4)).map(|i| (smc.read(&format!("F{i}Mn")).unwrap_or(0.0), smc.read(&format!("F{i}Mx")).unwrap_or(0.0))).collect()
        }
    };
    let out = limits
        .iter()
        .enumerate()
        .filter_map(|(i, &(min, max))| Some(Fan { rpm: smc.read(&format!("F{i}Ac"))?.max(0.0), min, max }))
        .collect();
    smc.limits = Some(limits);
    out
}

// ---- IOReport ----------------------------------------------------------------------------------

#[link(name = "IOReport", kind = "dylib")]
extern "C" {
    fn IOReportCopyChannelsInGroup(g: CFStringRef, sg: CFStringRef, a: u64, b: u64, c: u64) -> CFDictionaryRef;
    fn IOReportMergeChannels(a: CFDictionaryRef, b: CFDictionaryRef, null: CFTypeRef);
    fn IOReportCreateSubscription(
        a: *const c_void,
        ch: CFMutableDictionaryRef,
        out: *mut CFMutableDictionaryRef,
        d: u64,
        e: CFTypeRef,
    ) -> *const c_void;
    fn IOReportCreateSamples(s: *const c_void, ch: CFMutableDictionaryRef, null: CFTypeRef) -> CFDictionaryRef;
    fn IOReportCreateSamplesDelta(a: CFDictionaryRef, b: CFDictionaryRef, null: CFTypeRef) -> CFDictionaryRef;
    fn IOReportChannelGetGroup(c: CFDictionaryRef) -> CFStringRef;
    fn IOReportChannelGetSubGroup(c: CFDictionaryRef) -> CFStringRef;
    fn IOReportChannelGetChannelName(c: CFDictionaryRef) -> CFStringRef;
    fn IOReportChannelGetUnitLabel(c: CFDictionaryRef) -> CFStringRef;
    fn IOReportSimpleGetIntegerValue(c: CFDictionaryRef, i: i32) -> i64;
    fn IOReportStateGetCount(c: CFDictionaryRef) -> i32;
    fn IOReportStateGetNameForIndex(c: CFDictionaryRef, i: i32) -> CFStringRef;
    fn IOReportStateGetResidency(c: CFDictionaryRef, i: i32) -> i64;
}

fn s(r: CFStringRef) -> String {
    if r.is_null() {
        return String::new();
    }
    // SAFETY: a borrowed (get rule) string from IOReport.
    unsafe { CFString::wrap_under_get_rule(r) }.to_string()
}

/// Clock table (MHz) of a `pmgr` property: pairs of (frequency, voltage) as u32. Older chips
/// store Hz, M4 and later kHz.
fn table(name: &str) -> Vec<f32> {
    let mut out = vec![];
    let key = CFString::new(name);
    // SAFETY: plain IOKit calls; every object obtained is released or adopted.
    unsafe {
        let mut iter = 0;
        if IOServiceGetMatchingServices(0, IOServiceNameMatching(c"pmgr".as_ptr()) as CFDictionaryRef, &mut iter) != 0 {
            return out;
        }
        loop {
            let svc = IOIteratorNext(iter);
            if svc == 0 {
                break;
            }
            let v = IORegistryEntryCreateCFProperty(svc, key.as_concrete_TypeRef(), kCFAllocatorDefault, 0);
            IOObjectRelease(svc);
            if v.is_null() || !out.is_empty() {
                if !v.is_null() {
                    drop(CFType::wrap_under_create_rule(v));
                }
                continue;
            }
            if let Some(d) = CFType::wrap_under_create_rule(v).downcast::<CFData>() {
                out = d.bytes().as_chunks::<8>().0.iter().map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32).collect();
            }
        }
        IOObjectRelease(iter);
    }
    let div = if out.iter().any(|&f| f > 1e8) { 1e6 } else { 1e3 };
    out.iter().map(|f| f / div).filter(|&f| f > 0.0).collect()
}

/// Average clock from time spent per state: states after IDLE / DOWN / OFF map onto `freqs` in
/// order. GPUs list a few more states than their table has entries; those extra top states
/// are left out.
pub fn avg_mhz(states: &[(String, i64)], freqs: &[f32]) -> Option<f32> {
    let first = states.iter().position(|(n, _)| !matches!(n.as_str(), "IDLE" | "DOWN" | "OFF"))?;
    let active = states[first..].iter().zip(freqs);
    let total: i64 = active.clone().map(|(s, _)| s.1).sum();
    (total > 0).then(|| active.map(|(s, f)| s.1 as f32 * f).sum::<f32>() / total as f32)
}

/// Slot of an energy channel in (CPU, GPU, Neural Engine, DRAM), if read at all.
fn wanted_energy(name: &str) -> Option<usize> {
    match name {
        "CPU Energy" => Some(0),
        "GPU Energy" => Some(1),
        n if n.starts_with("ANE") => Some(2),
        n if n.starts_with("DRAM") => Some(3),
        _ => None,
    }
}

struct Report {
    sub: *const c_void,
    chans: CFMutableDictionary<CFString, CFType>,
    prev: Option<(CFDictionary<CFString, CFType>, Instant)>,
    e_freqs: Vec<f32>,
    p_freqs: Vec<f32>,
    gpu_freqs: Vec<f32>,
    /// Blocks whose energy counter ever moved: macOS 27 leaves some at zero for apps.
    seen: [bool; 4],
}

// SAFETY: the subscription is only used from the sampler thread that owns the `Report`.
unsafe impl Send for Report {}

impl Report {
    fn open() -> Option<Self> {
        let groups =
            [("Energy Model", None), ("CPU Stats", Some("CPU Complex Performance States")), ("GPU Stats", Some("GPU Performance States"))];
        // SAFETY: IOReport create-rule dictionaries adopted; merge copies into the first.
        unsafe {
            let mut all: Option<CFDictionary<CFString, CFType>> = None;
            for (g, sg) in groups {
                let g = CFString::new(g);
                let sg = sg.map(CFString::new);
                let d = IOReportCopyChannelsInGroup(
                    g.as_concrete_TypeRef(),
                    sg.as_ref().map_or(ptr::null(), |s| s.as_concrete_TypeRef()),
                    0,
                    0,
                    0,
                );
                if d.is_null() {
                    continue;
                }
                let d = CFDictionary::<CFString, CFType>::wrap_under_create_rule(d);
                match &all {
                    Some(a) => IOReportMergeChannels(a.as_concrete_TypeRef(), d.as_concrete_TypeRef(), ptr::null()),
                    None => all = Some(d),
                }
            }
            let all = all?;
            // Keep only the channels read below: sampling cost grows with the channel count.
            let key = CFString::from_static_string("IOReportChannels");
            let list = all.find(&key).and_then(|v| v.downcast::<CFArray>())?;
            let keep: Vec<CFType> = list
                .iter()
                .filter(|c| {
                    let c = **c as CFDictionaryRef;
                    let n = s(IOReportChannelGetChannelName(c));
                    match s(IOReportChannelGetGroup(c)).as_str() {
                        "Energy Model" => wanted_energy(&n).is_some(),
                        _ => true,
                    }
                })
                .map(|c| CFType::wrap_under_get_rule(*c as CFTypeRef))
                .collect();
            let mut chans = CFMutableDictionary::<CFString, CFType>::wrap_under_create_rule(
                core_foundation::dictionary::CFDictionaryCreateMutableCopy(kCFAllocatorDefault, 0, all.as_concrete_TypeRef()),
            );
            chans.set(key, CFArray::from_CFTypes(&keep).as_CFType());
            let mut out: CFMutableDictionaryRef = ptr::null_mut();
            let sub = IOReportCreateSubscription(ptr::null(), chans.as_concrete_TypeRef(), &mut out, 0, ptr::null());
            if !out.is_null() {
                drop(CFType::wrap_under_create_rule(out as CFTypeRef));
            }
            if sub.is_null() {
                return None;
            }
            Some(Report {
                sub,
                chans,
                prev: None,
                e_freqs: table("voltage-states1-sram"),
                p_freqs: table("voltage-states5-sram"),
                gpu_freqs: table("voltage-states9-sram"),
                seen: [false; 4],
            })
        }
    }

    /// Watts per block and clocks since the previous call (nothing on the first).
    fn sample(&mut self, out: &mut Sensors) {
        // SAFETY: create-rule results adopted; channel dictionaries borrowed from the array.
        unsafe {
            let cur = IOReportCreateSamples(self.sub, self.chans.as_concrete_TypeRef(), ptr::null());
            if cur.is_null() {
                return;
            }
            let cur = CFDictionary::<CFString, CFType>::wrap_under_create_rule(cur);
            let now = Instant::now();
            let Some((prev, at)) = self.prev.replace((cur.clone(), now)) else { return };
            let secs = now.duration_since(at).as_secs_f32();
            let delta = IOReportCreateSamplesDelta(prev.as_concrete_TypeRef(), cur.as_concrete_TypeRef(), ptr::null());
            if delta.is_null() || secs <= 0.0 {
                return;
            }
            let delta = CFDictionary::<CFString, CFType>::wrap_under_create_rule(delta);
            let Some(items) = delta.find(CFString::from_static_string("IOReportChannels")).and_then(|v| v.downcast::<CFArray>()) else {
                return;
            };
            let mut watts: [f32; 4] = [0.0; 4]; // CPU, GPU, ANE, DRAM
            let (mut e, mut p): (Vec<f32>, Vec<f32>) = (vec![], vec![]);
            for item in items.iter() {
                let c = *item as CFDictionaryRef;
                let (group, name) = (s(IOReportChannelGetGroup(c)), s(IOReportChannelGetChannelName(c)));
                if group == "Energy Model" {
                    let j = IOReportSimpleGetIntegerValue(c, 0) as f32
                        / match s(IOReportChannelGetUnitLabel(c)).as_str() {
                            "mJ" => 1e3,
                            "uJ" => 1e6,
                            "nJ" => 1e9,
                            _ => continue,
                        };
                    if let Some(slot) = wanted_energy(&name) {
                        watts[slot] += j / secs;
                    }
                    continue;
                }
                let states = || {
                    (0..IOReportStateGetCount(c))
                        .map(|i| (s(IOReportStateGetNameForIndex(c, i)), IOReportStateGetResidency(c, i)))
                        .collect::<Vec<_>>()
                };
                if group == "CPU Stats" && s(IOReportChannelGetSubGroup(c)) == "CPU Complex Performance States" {
                    if name.starts_with("ECPU") {
                        e.extend(avg_mhz(&states(), &self.e_freqs));
                    } else if name.starts_with("PCPU") || name.starts_with("MCPU") {
                        p.extend(avg_mhz(&states(), &self.p_freqs));
                    }
                } else if group == "GPU Stats" && name == "GPUPH" {
                    out.gpu_mhz = avg_mhz(&states(), &self.gpu_freqs);
                }
            }
            for (i, (n, w)) in ["CPU", "GPU", "Neural Engine", "Memory (DRAM)"].iter().zip(watts).enumerate() {
                self.seen[i] |= w > 0.0;
                if self.seen[i] {
                    out.power.push((n.to_string(), w));
                }
            }
            let mean = |v: &[f32]| (!v.is_empty()).then(|| v.iter().sum::<f32>() / v.len() as f32);
            for (n, v) in [("Efficiency cores", mean(&e)), ("Performance cores", mean(&p))] {
                if let Some(v) = v {
                    out.cpu_mhz.push((n.into(), v));
                }
            }
        }
    }
}

/// Keeps the SMC connection and IOReport subscription open between readings.
#[derive(Default)]
pub struct Reader {
    smc: Option<Option<Smc>>,
    report: Option<Option<Report>>,
}

impl Reader {
    /// `full`: everything, for the dashboard (about 6 ms). Otherwise only what the menu bar
    /// items show, fan speeds and the system total (three SMC reads, well under 1 ms).
    pub fn read(&mut self, full: bool) -> Sensors {
        let mut out = Sensors::default();
        if let Some(smc) = self.smc.get_or_insert_with(Smc::open).as_mut() {
            out.fans = fans(smc);
            if full {
                out.power = rails(smc, &POWER, 500.0);
                out.voltage = rails(smc, &VOLTAGE, 30.0);
                out.current = rails(smc, &CURRENT, 20.0);
                out.system_w = out.power.iter().find(|r| r.0 == "System total").map(|r| r.1);
            } else {
                out.system_w = smc.read("PSTR").filter(|w| *w > 0.0 && *w < 500.0);
            }
        }
        if !full {
            self.report = None;
        } else if let Some(r) = self.report.get_or_insert_with(Report::open).as_mut() {
            r.sample(&mut out);
        }
        out
    }

    /// Drops the connection and subscription (dashboard closed).
    pub fn close(&mut self) {
        (self.smc, self.report) = (None, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_smc_types() {
        let mut b = [0u8; 32];
        b[..4].copy_from_slice(&12.5f32.to_le_bytes());
        assert_eq!(decode(fourcc("flt "), 4, &b), Some(12.5));
        b[..2].copy_from_slice(&[0x17, 0x70]); // 6000 rpm as fpe2 = 1500 * 4
        assert_eq!(decode(fourcc("fpe2"), 2, &b), Some(1500.0));
        assert_eq!(
            decode(fourcc("sp78"), 2, &[0x2d, 0x80].iter().chain([0u8; 30].iter()).copied().collect::<Vec<_>>().try_into().unwrap()),
            Some(45.5)
        );
        assert_eq!(decode(fourcc("ch8*"), 4, &b), None);
        assert_eq!(std::mem::size_of::<KeyData>(), 80, "AppleSMC expects 80 bytes");
    }

    #[test]
    fn averages_clock_states() {
        let st = |v: &[(&str, i64)]| v.iter().map(|(n, r)| (n.to_string(), *r)).collect::<Vec<_>>();
        let f = [1000.0, 2000.0];
        assert_eq!(avg_mhz(&st(&[("IDLE", 50), ("V0P0", 1), ("V1P0", 3)]), &f), Some(1750.0));
        assert_eq!(avg_mhz(&st(&[("IDLE", 50), ("V0P0", 0), ("V1P0", 0)]), &f), None, "idle all along");
        assert_eq!(avg_mhz(&st(&[("OFF", 9), ("P1", 1), ("P2", 1), ("P3", 5)]), &f), Some(1500.0), "extra states ignored");
        assert_eq!(avg_mhz(&st(&[("IDLE", 1), ("V0P0", 1)]), &[]), None, "no table");
    }

    /// Live: `cargo test -- --ignored live_sensors --nocapture`.
    #[test]
    #[ignore]
    fn live_sensors() {
        let mut r = Reader::default();
        let _ = r.read(true);
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let t = Instant::now();
        let s = r.read(true);
        eprintln!("{:?} in {:?}", s, t.elapsed());
        let t = Instant::now();
        let mut o = Sensors::default();
        r.report.as_mut().unwrap().as_mut().unwrap().sample(&mut o);
        eprintln!("ioreport {:?}", t.elapsed());
        let t = Instant::now();
        let light = r.read(false);
        eprintln!("menu bar read {:?}: {light:?}", t.elapsed());
    }
}
