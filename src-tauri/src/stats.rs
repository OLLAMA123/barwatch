//! Stats part: CPU, memory, GPU, disks, network, Wi-Fi, battery, sensors, Bluetooth, processes.
//!
//! Memory discipline: fixed-size ring buffers, selective sysinfo refreshes, and the heavy
//! parts (sensors, Wi-Fi, Bluetooth, process list) are only read while the UI is open.

use crate::{cycles, history, mach, wifi::Wifi};
use serde::Serialize;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use sysinfo::{
    Components, CpuRefreshKind, DiskRefreshKind, Disks, Gpus, MemoryRefreshKind, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System,
};

#[cfg(target_os = "macos")]
use crate::iokit;
#[cfg(not(target_os = "macos"))]
mod iokit {
    pub type Battery = serde_json::Value;
    #[derive(serde::Serialize, Clone, Default)]
    pub struct Device;
    pub fn battery() -> Option<Battery> {
        None
    }
    pub fn bluetooth() -> Vec<Device> {
        vec![]
    }
}

#[cfg(target_os = "macos")]
use crate::sensors::Reader as SensorReader;
#[cfg(not(target_os = "macos"))]
#[derive(Default)]
struct SensorReader;
#[cfg(not(target_os = "macos"))]
impl SensorReader {
    fn read(&mut self, _: bool) -> Sensors {
        Sensors::default()
    }
    fn close(&mut self) {}
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Fan {
    pub rpm: f32,
    pub min: f32,
    pub max: f32,
}

/// One SMC or IOReport reading: (name, value) in watts, volts or amperes.
pub type Reading = (String, f32);

/// Fans, power rails and clocks (`sensors`), read only while shown.
#[derive(Serialize, Clone, Debug, Default)]
pub struct Sensors {
    pub fans: Vec<Fan>,
    pub power: Vec<Reading>,
    pub voltage: Vec<Reading>,
    pub current: Vec<Reading>,
    /// Whole-Mac power draw (SMC "System Total"), watts.
    pub system_w: Option<f32>,
    /// Average clock per CPU cluster, MHz.
    pub cpu_mhz: Vec<Reading>,
    pub gpu_mhz: Option<f32>,
}

/// Samples kept per sparkline.
pub const HIST: usize = 90;

#[derive(Default)]
struct Ring(VecDeque<f32>);

impl Ring {
    fn push(&mut self, v: f32) {
        if self.0.len() == HIST {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }
    fn to_vec(&self) -> Vec<f32> {
        self.0.iter().copied().collect()
    }
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Iface {
    pub name: String,
    pub ips: Vec<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Temp {
    pub label: String,
    pub c: f32,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Vol {
    pub name: String,
    pub mount: String,
    pub used: u64,
    pub total: u64,
    pub removable: bool,
}

#[derive(Serialize, Clone, Default)]
pub struct Snapshot {
    pub host: String,
    pub os: String,
    pub uptime: u64,
    pub cpu: f32,
    pub cpu_user: f32,
    pub cpu_system: f32,
    pub cpu_idle: f32,
    /// Busy percent per logical core. Efficiency cores come first, then performance cores.
    pub cores: Vec<f32>,
    pub pcores: u32,
    pub ecores: u32,
    pub load: [f64; 3],
    pub cpu_hist: Vec<f32>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub mem_app: u64,
    pub mem_wired: u64,
    pub mem_compressed: u64,
    pub mem_cached: u64,
    pub mem_free: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    /// 0 unknown, 1 normal, 2 warning, 3 critical.
    pub mem_pressure: u8,
    pub mem_hist: Vec<f32>,
    pub gpu: Option<f32>,
    pub gpu_name: Option<String>,
    pub gpu_hist: Vec<f32>,
    pub disk_used: u64,
    pub disk_total: u64,
    pub disk_read: f64,
    pub disk_write: f64,
    pub disks: Vec<Vol>,
    pub net_down: f64,
    pub net_up: f64,
    pub down_hist: Vec<f32>,
    pub up_hist: Vec<f32>,
    pub session_down: u64,
    pub session_up: u64,
    pub today_down: u64,
    pub today_up: u64,
    /// Today's top apps by traffic (name, down, up); only while the dashboard is open.
    pub apps_today: Vec<(String, u64, u64)>,
    /// All apps' traffic today, so the dashboard can show what no app was seen for.
    pub apps_total: (u64, u64),
    pub ifaces: Vec<Iface>,
    pub wifi: Option<Wifi>,
    pub battery: Option<iokit::Battery>,
    /// Battery cycle count and modelled cycles saved on AC.
    pub cycles: Option<cycles::Report>,
    pub temps: Vec<Temp>,
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub bluetooth: Vec<iokit::Device>,
    /// Fans, power, voltage, current, clocks.
    pub sensors: Option<Sensors>,
}

/// What the caller needs this tick. Anything not asked for is not read.
#[derive(Default)]
pub struct Want {
    pub gpu: bool,
    pub battery: bool,
    pub temps: bool,
    /// Wi-Fi name, for the keep-awake network trigger.
    pub wifi: bool,
    /// UI is open: also read per-core load, interfaces, Wi-Fi, sensors and Bluetooth.
    pub detail: bool,
    /// Count traffic per app (`netapps`).
    pub net_apps: bool,
    /// Fans, power and clocks for a menu bar item (the dashboard reads them anyway).
    pub sensors: bool,
    /// Disk space for the Disk module or the free-space alert. Reading it asks macOS's
    /// purgeable-space service (CacheDelete), so it is skipped when nothing shows it.
    pub disk: bool,
}

pub struct Sampler {
    sys: System,
    net_bytes: mach::NetBytes,
    disks: Disks,
    gpus: Option<Gpus>,
    host: String,
    os: String,
    last: Instant,
    n: u64,
    cpu_h: Ring,
    mem_h: Ring,
    gpu_h: Ring,
    down_h: Ring,
    up_h: Ring,
    disk: (u64, u64),
    disk_io: (f64, f64),
    /// Last disk read: I/O counters are bytes since then, not since the last tick.
    disk_at: Instant,
    /// The previous tick read the details (dashboard open).
    detail: bool,
    vols: Vec<Vol>,
    ticks: Option<mach::Ticks>,
    load: mach::CpuLoad,
    perf: (u32, u32),
    session: (u64, u64),
    usage: history::Usage,
    usage_path: PathBuf,
    usage_saved: Instant,
    batt: Option<iokit::Battery>,
    cycles: cycles::Tracker,
    temps: Vec<Temp>,
    /// Sensor list, kept between ticks: enumerating it is far dearer than refreshing it.
    comps: Option<Components>,
    /// Last Wi-Fi reading: about 4 ms each, for a name and signal that change slowly.
    wifi: Option<Wifi>,
    sensors: SensorReader,
    #[cfg(target_os = "macos")]
    net_apps: crate::netapps::Tracker,
    net_apps_at: Option<Instant>,
    /// Interface bytes since the last per-app reading.
    net_apps_bytes: u64,
}

#[cfg(target_os = "macos")]
fn mem_pressure() -> u8 {
    let mut v: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: valid NUL-terminated name and a correctly sized out buffer.
    let r = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            (&mut v as *mut libc::c_int).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    match (r, v) {
        (0, 1) => 1,
        (0, 2) => 2,
        (0, 4) => 3,
        _ => 0,
    }
}
#[cfg(not(target_os = "macos"))]
fn mem_pressure() -> u8 {
    0
}

/// Interfaces that carry real traffic. Summing VPN/tunnel/bridge interfaces would count
/// the same bytes twice.
fn counts_for_traffic(name: &str) -> bool {
    name.starts_with("en") || name.starts_with("pdp_ip") || name.starts_with("eth") || name.starts_with("wl")
}

fn is_link_local(a: &std::net::IpAddr) -> bool {
    match a {
        std::net::IpAddr::V4(v) => v.is_link_local(),
        std::net::IpAddr::V6(v) => (v.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// Interfaces with an address worth showing, read with `getifaddrs`.
#[cfg(target_os = "macos")]
fn ifaces() -> Vec<Iface> {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    let mut out: Vec<Iface> = vec![];
    let mut head = std::ptr::null_mut();
    // SAFETY: the list is only read until `freeifaddrs`; `sa_family` says which sockaddr each
    // address is, and both are at least as large as the struct read.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut p = head;
        while !p.is_null() {
            let a = &*p;
            p = a.ifa_next;
            if a.ifa_addr.is_null() {
                continue;
            }
            let ip = match (*a.ifa_addr).sa_family as libc::c_int {
                libc::AF_INET => IpAddr::V4(Ipv4Addr::from(
                    std::ptr::read_unaligned(a.ifa_addr.cast::<libc::sockaddr_in>()).sin_addr.s_addr.to_ne_bytes(),
                )),
                libc::AF_INET6 => {
                    IpAddr::V6(Ipv6Addr::from(std::ptr::read_unaligned(a.ifa_addr.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr))
                }
                _ => continue,
            };
            if ip.is_loopback() || is_link_local(&ip) {
                continue;
            }
            let (name, ip) = (std::ffi::CStr::from_ptr(a.ifa_name).to_string_lossy(), ip.to_string());
            match out.iter_mut().find(|i| i.name == name) {
                Some(i) if i.ips.contains(&ip) => {}
                Some(i) => i.ips.push(ip),
                None => out.push(Iface { name: name.into_owned(), ips: vec![ip] }),
            }
        }
        libc::freeifaddrs(head);
    }
    out
}
#[cfg(not(target_os = "macos"))]
fn ifaces() -> Vec<Iface> {
    vec![]
}

fn volumes(disks: &Disks) -> Vec<Vol> {
    let mut out: Vec<Vol> = vec![];
    for d in disks.iter() {
        let mount = d.mount_point().to_string_lossy().into_owned();
        // Hide the macOS system plumbing (VM, Preboot, snapshots, firmlinked duplicates of `/`).
        let plumbing = mount.starts_with("/System/Volumes/") && mount != "/System/Volumes/Data";
        if plumbing || mount.starts_with("/private") || d.total_space() == 0 {
            continue;
        }
        let name = if mount == "/System/Volumes/Data" || mount == "/" {
            "Macintosh HD".to_string()
        } else {
            d.name().to_string_lossy().into_owned()
        };
        if out.iter().any(|v| v.name == name && v.total == d.total_space()) {
            continue;
        }
        out.push(Vol {
            name,
            mount,
            used: d.total_space().saturating_sub(d.available_space()),
            total: d.total_space(),
            removable: d.is_removable(),
        });
    }
    out
}

impl Sampler {
    pub fn new(usage_path: &Path) -> Self {
        let kind = RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::nothing().with_usage())
            .with_memory(MemoryRefreshKind::nothing().with_ram().with_swap());
        let sys = System::new_with_specifics(kind).expect("sysinfo System");
        let mut disks = Disks::new().expect("sysinfo Disks");
        disks.refresh_specifics(true, DiskRefreshKind::nothing().with_storage().with_io_usage());
        // Read once so the first tick counts from now, as sysinfo's own first read did.
        let mut net_bytes = mach::NetBytes::default();
        net_bytes.delta(counts_for_traffic);
        Self {
            sys,
            net_bytes,
            disks,
            gpus: None,
            host: System::host_name().unwrap_or_default(),
            os: System::long_os_version().unwrap_or_default(),
            last: Instant::now(),
            n: 0,
            cpu_h: Ring::default(),
            mem_h: Ring::default(),
            gpu_h: Ring::default(),
            down_h: Ring::default(),
            up_h: Ring::default(),
            disk: (0, 0),
            disk_io: (0.0, 0.0),
            disk_at: Instant::now(),
            detail: false,
            vols: vec![],
            ticks: mach::cpu_ticks(),
            load: mach::CpuLoad::default(),
            perf: mach::perf_cores(),
            session: (0, 0),
            usage: history::Usage::load(usage_path),
            usage_path: usage_path.to_path_buf(),
            usage_saved: Instant::now(),
            batt: None,
            cycles: cycles::Tracker::new(usage_path.parent().unwrap_or(Path::new("."))),
            temps: vec![],
            comps: None,
            wifi: None,
            sensors: SensorReader::default(),
            #[cfg(target_os = "macos")]
            net_apps: crate::netapps::Tracker::default(),
            net_apps_at: None,
            net_apps_bytes: 0,
        }
    }

    pub fn tick(&mut self, want: &Want) -> Arc<Snapshot> {
        let dt = self.last.elapsed().as_secs_f64().max(0.05);
        self.last = Instant::now();
        self.n += 1;

        self.sys.refresh_memory();

        // CPU from the Mach tick counters (total, user / system / idle, per core). sysinfo reads
        // the same counters again, so it only runs when they are not available yet.
        let mut from_ticks = false;
        if let Some(cur) = mach::cpu_ticks() {
            if let Some(prev) = &self.ticks {
                if prev.len() == cur.len() {
                    self.load = mach::load_between(prev, &cur);
                    from_ticks = true;
                }
            }
            self.ticks = Some(cur);
        }
        if !from_ticks {
            self.sys.refresh_cpu_usage();
        }

        let (down, up) = self.net_bytes.delta(counts_for_traffic);
        self.session = (self.session.0 + down, self.session.1 + up);
        let new_day = self.usage.add(&history::local_date(history::unix_now()), down, up);
        #[cfg(target_os = "macos")]
        {
            self.net_apps_bytes += down + up;
            // Every 5 s while traffic flows, else once a minute: connection counters are
            // cumulative, so a later reading still attributes the bytes, and an idle Mac spawns
            // almost nothing.
            let busy_every = if want.detail { 5 } else { 15 };
            let due = self.net_apps_at.is_none_or(|t| {
                let s = t.elapsed().as_secs();
                s >= 60 || s >= busy_every && self.net_apps_bytes >= 256 << 10
            });
            if want.net_apps && due {
                (self.net_apps_at, self.net_apps_bytes) = (Some(Instant::now()), 0);
                let apps = self.net_apps.sample();
                self.usage.add_apps(&apps);
            } else if !want.net_apps && self.net_apps_at.take().is_some() {
                // Off: the next start primes again instead of counting the gap.
                self.net_apps = crate::netapps::Tracker::default();
            }
        }
        if new_day || self.usage_saved.elapsed().as_secs() >= 300 {
            let _ = self.usage.save(&self.usage_path);
            self.usage_saved = Instant::now();
        }
        let (down, up) = (down as f64 / dt, up as f64 / dt);

        // Free space costs about 25 ms (it asks macOS's purgeable-space service): when the dashboard
        // opens, then every 15 ticks while shown, every 150 otherwise (the menu's disk row). The
        // dashboard's read / write rates are about 1 ms, so they are read every tick there.
        let space = want.detail && !self.detail || (want.detail || want.disk) && self.n % 15 == 1 || self.n % 150 == 1;
        if space || want.detail {
            let kind = if space { DiskRefreshKind::nothing().with_storage() } else { DiskRefreshKind::nothing() };
            self.disks.refresh_specifics(true, kind.with_io_usage());
            if space {
                self.vols = volumes(&self.disks);
            }
            let data = self
                .disks
                .iter()
                .find(|d| d.mount_point() == Path::new("/System/Volumes/Data"))
                .or_else(|| self.disks.iter().find(|d| d.mount_point() == Path::new("/")));
            if let Some(d) = data {
                if space {
                    self.disk = (d.total_space().saturating_sub(d.available_space()), d.total_space());
                }
                let (io, secs) = (d.usage(), self.disk_at.elapsed().as_secs_f64().max(0.05));
                self.disk_io = (io.read_bytes as f64 / secs, io.written_bytes as f64 / secs);
            }
            self.disk_at = Instant::now();
        }
        self.detail = want.detail;

        let (mut gpu, mut gpu_name) = (None, None);
        if want.gpu || want.detail {
            if self.gpus.is_none() {
                self.gpus = Gpus::new_with_refreshed_list().ok();
            }
            if let Some(g) = self.gpus.as_mut() {
                g.refresh(false);
                if let Some(first) = g.iter().next() {
                    gpu = first.usage();
                    gpu_name = first.model().map(str::to_string);
                }
            }
        } else {
            // Not shown anywhere: free the GPU list instead of keeping it after the UI closed.
            self.gpus = None;
        }

        let cpu = if from_ticks { (100.0 - self.load.idle).clamp(0.0, 100.0) } else { self.sys.global_cpu_usage() };
        let mem = mach::memory();
        let mem_total = self.sys.total_memory();
        // Activity Monitor's "Memory Used" when the Mach numbers are available.
        let mem_used = mem.map_or_else(|| self.sys.used_memory(), |m| m.used().min(mem_total));
        self.cpu_h.push(cpu);
        self.mem_h.push(100.0 * mem_used as f32 / mem_total.max(1) as f32);
        self.down_h.push(down as f32);
        self.up_h.push(up as f32);
        if let Some(g) = gpu {
            self.gpu_h.push(g);
        }

        let m = mem.unwrap_or_default();
        let mut s = Snapshot {
            host: self.host.clone(),
            os: self.os.clone(),
            cpu,
            cpu_user: self.load.user,
            cpu_system: self.load.system,
            cpu_idle: self.load.idle,
            pcores: self.perf.0,
            ecores: self.perf.1,
            cpu_hist: self.cpu_h.to_vec(),
            mem_used,
            mem_total,
            mem_app: m.app,
            mem_wired: m.wired,
            mem_compressed: m.compressed,
            mem_cached: m.cached,
            mem_free: m.free,
            swap_used: self.sys.used_swap(),
            swap_total: self.sys.total_swap(),
            mem_pressure: mem_pressure(),
            mem_hist: self.mem_h.to_vec(),
            gpu,
            gpu_name,
            gpu_hist: self.gpu_h.to_vec(),
            disk_used: self.disk.0,
            disk_total: self.disk.1,
            disk_read: self.disk_io.0,
            disk_write: self.disk_io.1,
            net_down: down,
            net_up: up,
            down_hist: self.down_h.to_vec(),
            up_hist: self.up_h.to_vec(),
            session_down: self.session.0,
            session_up: self.session.1,
            today_down: self.usage.down,
            today_up: self.usage.up,
            apps_today: if want.detail { history::top_apps(&self.usage.apps, 8) } else { vec![] },
            apps_total: self.usage.apps.values().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1)),
            ..Snapshot::default()
        };

        let fresh_batt = want.battery || self.n % 30 == 1 || (want.detail && self.n % 3 == 1);
        if fresh_batt {
            self.batt = iokit::battery();
        }
        s.battery = self.batt.clone();
        if fresh_batt {
            if let Some(b) = self.batt.as_ref() {
                self.cycles.observe(b, history::unix_now());
            }
        }
        s.cycles = self.cycles.report(history::unix_now());
        if want.temps || want.detail {
            // About 45 ms (a round trip per sensor to the system's HID service) for values that
            // change slowly: every 5th tick.
            let fresh = self.comps.is_none();
            if fresh {
                self.comps = Components::new_with_refreshed_list().ok();
            }
            let due = fresh || self.n % 5 == 1;
            if let Some(c) = self.comps.as_mut().filter(|_| due) {
                if !fresh {
                    c.refresh(false);
                }
                self.temps = read_temps(c);
            }
            (s.cpu_temp, s.gpu_temp) = summarize_temps(&self.temps);
            s.temps = self.temps.clone();
        } else {
            self.comps = None;
        }
        if want.sensors || want.detail {
            s.sensors = Some(self.sensors.read(want.detail));
        } else {
            self.sensors.close();
        }
        if want.wifi || want.detail {
            // Every 3rd tick, or at once when nothing is cached yet (also while disconnected).
            if self.wifi.is_none() || self.n % 3 == 1 {
                self.wifi = crate::wifi::read();
            }
            s.wifi = self.wifi.clone();
        } else {
            self.wifi = None;
        }
        if want.detail {
            s.uptime = System::uptime().unwrap_or(0);
            if let Ok(l) = System::load_average() {
                s.load = [l.one, l.five, l.fifteen];
            }
            s.cores =
                if self.load.cores.is_empty() { self.sys.cpus().iter().map(|c| c.usage()).collect() } else { self.load.cores.clone() };
            s.disks = self.vols.clone();
            s.ifaces = ifaces();
            if self.n % 5 == 1 {
                s.bluetooth = iokit::bluetooth();
            }
        }
        Arc::new(s)
    }
}

fn read_temps(c: &Components) -> Vec<Temp> {
    let mut t: Vec<Temp> = c
        .iter()
        .filter_map(|c| c.temperature().map(|v| Temp { label: c.label().to_string(), c: v }))
        .filter(|t| t.c > 0.0 && t.c < 150.0)
        .collect();
    t.sort_by(|a, b| a.label.cmp(&b.label));
    t
}

/// Average of the CPU-ish and GPU-ish sensors (Apple Silicon names them `PMU tdie*`,
/// `*ACC*`, `GPU*`; Intel Macs say `CPU`/`GPU`).
pub fn summarize_temps(t: &[Temp]) -> (Option<f32>, Option<f32>) {
    let avg = |pred: &dyn Fn(&str) -> bool| {
        let v: Vec<f32> = t.iter().filter(|x| pred(&x.label.to_lowercase())).map(|x| x.c).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f32>() / v.len() as f32)
    };
    let gpu = avg(&|l| l.contains("gpu"));
    let cpu = avg(&|l| l.contains("cpu") || l.contains("tdie") || l.contains("pacc") || l.contains("eacc") || l.contains("soc"));
    (cpu, gpu)
}

#[derive(Serialize, Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    pub name: String,
    pub cpu: f32,
    pub mem: u64,
    /// Disk bytes per second (read + write) since the previous refresh.
    pub io: f64,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct TopProcs {
    pub cpu: Vec<Proc>,
    pub mem: Vec<Proc>,
    pub disk: Vec<Proc>,
}

/// A process's physical footprint: the "Memory" column of Activity Monitor. Resident size
/// counts shared framework pages and reads several times too high for most apps. `None` for
/// processes of other users, which only root may inspect.
#[cfg(target_os = "macos")]
fn footprint(pid: u32) -> Option<u64> {
    // SAFETY: zeroed POD out-struct of the size the V4 flavour writes.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V4, (&mut info as *mut libc::rusage_info_v4).cast()) };
    (r == 0).then_some(info.ri_phys_footprint)
}
#[cfg(not(target_os = "macos"))]
fn footprint(_: u32) -> Option<u64> {
    None
}

/// Process table. Created on demand and dropped when the Processes tab closes: it is
/// the only part of the app whose memory grows with the machine's workload.
pub struct Procs {
    sys: System,
    last: Instant,
}

impl Procs {
    pub fn new() -> Self {
        Self { sys: System::new().expect("sysinfo System"), last: Instant::now() }
    }

    pub fn top(&mut self, n: usize) -> TopProcs {
        let dt = self.last.elapsed().as_secs_f64().max(0.2);
        self.last = Instant::now();
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory().with_disk_usage(),
        );
        let all: Vec<Proc> = self
            .sys
            .processes()
            .iter()
            .map(|(pid, p)| {
                let io = p.disk_usage();
                Proc {
                    pid: pid.as_u32(),
                    name: p.name().to_string_lossy().into_owned(),
                    cpu: p.cpu_usage(),
                    mem: footprint(pid.as_u32()).unwrap_or_else(|| p.memory()),
                    io: (io.read_bytes + io.written_bytes) as f64 / dt,
                }
            })
            .collect();
        let top = |key: &dyn Fn(&Proc) -> f64| {
            let mut v = all.clone();
            v.sort_by(|a, b| key(b).total_cmp(&key(a)));
            v.truncate(n);
            v
        };
        TopProcs { cpu: top(&|p| p.cpu as f64), mem: top(&|p| p.mem as f64), disk: top(&|p| p.io) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_latest() {
        let mut r = Ring::default();
        (0..HIST + 10).for_each(|i| r.push(i as f32));
        let v = r.to_vec();
        assert_eq!(v.len(), HIST);
        assert_eq!(v[0], 10.0);
        assert_eq!(*v.last().unwrap(), (HIST + 9) as f32);
    }

    #[test]
    fn traffic_interfaces() {
        assert!(counts_for_traffic("en0"));
        assert!(!counts_for_traffic("utun3"));
        assert!(!counts_for_traffic("lo0"));
        assert!(!counts_for_traffic("bridge0"));
    }

    #[test]
    fn temperature_summary() {
        let t = |l: &str, c| Temp { label: l.into(), c };
        let (cpu, gpu) = summarize_temps(&[t("PMU tdie1", 50.0), t("PMU tdie2", 60.0), t("GPU MTR Temp Sensor1", 40.0), t("NAND", 30.0)]);
        assert_eq!(cpu, Some(55.0));
        assert_eq!(gpu, Some(40.0));
        assert_eq!(summarize_temps(&[]), (None, None));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn own_footprint_is_read() {
        let fp = footprint(std::process::id()).expect("own footprint");
        assert!(fp > 1 << 20, "footprint {fp}");
    }

    /// Same interfaces and addresses sysinfo lists (order aside).
    #[cfg(target_os = "macos")]
    #[test]
    fn ifaces_match_sysinfo() {
        let nets = sysinfo::Networks::new_with_refreshed_list().unwrap();
        let mut theirs: Vec<(String, Vec<String>)> = nets
            .iter()
            .filter_map(|(n, d)| {
                let mut ips: Vec<String> = d
                    .ip_networks()
                    .iter()
                    .map(|n| n.addr)
                    .filter(|a| !a.is_loopback() && !is_link_local(a))
                    .map(|a| a.to_string())
                    .collect();
                ips.sort();
                (!ips.is_empty()).then(|| (n.to_string_lossy().into_owned(), ips))
            })
            .collect();
        let mut mine: Vec<(String, Vec<String>)> = ifaces()
            .into_iter()
            .map(|i| {
                let mut ips = i.ips;
                ips.sort();
                (i.name, ips)
            })
            .collect();
        theirs.sort();
        mine.sort();
        assert_eq!(mine, theirs);
    }

    #[test]
    fn sampler_smoke() {
        let path = std::env::temp_dir().join(format!("barwatch-usage-{}.json", std::process::id()));
        let mut s = Sampler::new(&path);
        let want = Want { temps: true, detail: true, ..Want::default() };
        s.tick(&want);
        std::thread::sleep(std::time::Duration::from_millis(250));
        let snap = s.tick(&want);
        assert!(snap.mem_total > 0 && snap.mem_used <= snap.mem_total);
        assert!(snap.cpu >= 0.0);
        assert!(!snap.cores.is_empty());
        assert!((snap.cpu_user + snap.cpu_system + snap.cpu_idle - 100.0).abs() < 1.0);
        assert!(!snap.disks.is_empty(), "no volumes");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    #[ignore]
    fn bench_parts() {
        fn t<R>(name: &str, mut f: impl FnMut() -> R) {
            (0..10).for_each(|_| _ = std::hint::black_box(f()));
            let t0 = Instant::now();
            (0..100).for_each(|_| _ = std::hint::black_box(f()));
            println!("part {name}: {:.3} ms", t0.elapsed().as_secs_f64() * 10.0);
        }
        let mut s = Sampler::new(&std::env::temp_dir().join("bw-parts.json"));
        t("cpu_ticks", mach::cpu_ticks);
        t("mach memory", || {
            std::hint::black_box(mach::memory());
        });
        t("mem_pressure", || {
            std::hint::black_box(mem_pressure());
        });
        t("sys refresh_memory", || s.sys.refresh_memory());
        t("ifaces", ifaces);
        t("disks io", || s.disks.refresh_specifics(true, DiskRefreshKind::nothing().with_io_usage()));
        t("battery", iokit::battery);
        t("bluetooth", iokit::bluetooth);
        t("wifi", crate::wifi::read);
        let mut r = SensorReader::default();
        t("sensors detail", || r.read(true));
        let mut c = Components::new_with_refreshed_list().unwrap();
        t("components refresh", || c.refresh(false));
        t("system uptime/load", || (System::uptime(), System::load_average()));
        let mut g = Gpus::new_with_refreshed_list().unwrap();
        t("gpu refresh", || g.refresh(false));
        t("tick bare", || s.tick(&Want::default()));
    }

    /// `cargo test -- --ignored --nocapture bench_tick`: per-call time of `tick` for the menu bar
    /// (no detail) and for the dashboard (detail).
    #[test]
    #[ignore]
    fn bench_tick() {
        let path = std::env::temp_dir().join(format!("barwatch-bench-{}.json", std::process::id()));
        let mut s = Sampler::new(&path);
        let bar = Want { battery: true, ..Want::default() };
        let dash = Want { battery: true, detail: true, ..Want::default() };
        for (name, want) in [("menu bar", &bar), ("dashboard", &dash)] {
            (0..40).for_each(|_| drop(s.tick(want)));
            let mut t: Vec<f64> = (0..300)
                .map(|_| {
                    let t0 = Instant::now();
                    std::hint::black_box(s.tick(want));
                    t0.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            t.sort_by(f64::total_cmp);
            println!("tick {name}: mean {:.3} ms, median {:.3} ms", t.iter().sum::<f64>() / t.len() as f64, t[t.len() / 2]);
        }
        let _ = std::fs::remove_file(path);
    }

    /// `cargo test -- --ignored --nocapture sensors` prints what this Mac reports.
    #[test]
    #[ignore]
    fn print_sensors() {
        let t = Components::new_with_refreshed_list().map(|c| read_temps(&c)).unwrap_or_default();
        t.iter().for_each(|x| println!("{:>28} {:.1}", x.label, x.c));
        println!("summary: {:?}", summarize_temps(&t));
        let w = crate::wifi::read();
        println!("wifi: {w:?}");
        println!("battery: {:?}", crate::iokit::battery());
        println!("bluetooth: {:?}", crate::iokit::bluetooth());
        println!("perf cores: {:?}", mach::perf_cores());
    }
}
