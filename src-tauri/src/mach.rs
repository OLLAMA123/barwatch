//! Mach host statistics: the CPU user/system/idle split per core and the memory breakdown
//! Activity Monitor shows (App, Wired, Compressed, Cached, Free). macOS only.

use serde::Serialize;

#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Breakdown {
    pub app: u64,
    pub wired: u64,
    pub compressed: u64,
    pub cached: u64,
    pub free: u64,
}

impl Breakdown {
    /// "Memory Used" in Activity Monitor.
    pub fn used(&self) -> u64 {
        self.app + self.wired + self.compressed
    }
}

/// (user, system, idle, nice) ticks per logical core. The counters wrap at `u32`.
pub type Ticks = Vec<[u32; 4]>;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct CpuLoad {
    pub user: f32,
    pub system: f32,
    pub idle: f32,
    /// Busy percent per logical core.
    pub cores: Vec<f32>,
}

/// Percentages over the interval between two tick snapshots.
pub fn load_between(prev: &Ticks, cur: &Ticks) -> CpuLoad {
    let (mut user, mut system, mut idle, mut total) = (0u64, 0u64, 0u64, 0u64);
    let mut cores = Vec::with_capacity(cur.len());
    for (p, c) in prev.iter().zip(cur) {
        let d: Vec<u64> = (0..4).map(|i| c[i].wrapping_sub(p[i]) as u64).collect();
        let t: u64 = d.iter().sum();
        cores.push(if t == 0 { 0.0 } else { 100.0 * (d[0] + d[1] + d[3]) as f32 / t as f32 });
        user += d[0] + d[3];
        system += d[1];
        idle += d[2];
        total += t;
    }
    let pct = |n: u64| if total == 0 { 0.0 } else { 100.0 * n as f32 / total as f32 };
    CpuLoad { user: pct(user), system: pct(system), idle: pct(idle), cores }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::sync::OnceLock;

    fn host() -> libc::mach_port_t {
        // One send right for the whole process: mach_host_self() adds a reference per call.
        static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
        // SAFETY: plain mach call without arguments.
        #[allow(deprecated)] // libc's own mach bindings are all this module needs
        *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
    }

    pub fn cpu_ticks() -> Option<Ticks> {
        let mut count: libc::natural_t = 0;
        let mut info: libc::processor_info_array_t = std::ptr::null_mut();
        let mut info_count: libc::mach_msg_type_number_t = 0;
        // SAFETY: standard mach call; the returned array is released with vm_deallocate below.
        unsafe {
            let r = libc::host_processor_info(host(), libc::PROCESSOR_CPU_LOAD_INFO, &mut count, &mut info, &mut info_count);
            if r != 0 || info.is_null() {
                return None;
            }
            let raw = std::slice::from_raw_parts(info as *const u32, info_count as usize);
            let ticks = raw.as_chunks::<4>().0.to_vec();
            #[allow(deprecated)]
            let task = libc::mach_task_self();
            libc::vm_deallocate(
                task,
                info as libc::vm_address_t,
                info_count as libc::vm_size_t * std::mem::size_of::<i32>() as libc::vm_size_t,
            );
            Some(ticks)
        }
    }

    pub fn memory() -> Option<Breakdown> {
        // SAFETY: zeroed POD struct filled by the kernel; count matches the struct size.
        let mut vm: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let r =
            unsafe { libc::host_statistics64(host(), libc::HOST_VM_INFO64, (&mut vm as *mut libc::vm_statistics64).cast(), &mut count) };
        if r != 0 {
            return None;
        }
        // SAFETY: sysconf has no preconditions.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        let (internal, purgeable) = (vm.internal_page_count as u64, vm.purgeable_count as u64);
        Some(Breakdown {
            app: internal.saturating_sub(purgeable) * page,
            wired: vm.wire_count as u64 * page,
            compressed: vm.compressor_page_count as u64 * page,
            cached: (vm.external_page_count as u64 + purgeable) * page,
            free: vm.free_count as u64 * page,
        })
    }

    /// (performance cores, efficiency cores); `(0, 0)` on Intel Macs.
    pub fn perf_cores() -> (u32, u32) {
        let read = |name: &std::ffi::CStr| -> u32 {
            let mut v: libc::c_int = 0;
            let mut len = std::mem::size_of::<libc::c_int>();
            // SAFETY: valid NUL-terminated name and a correctly sized out buffer.
            let r = unsafe { libc::sysctlbyname(name.as_ptr(), (&mut v as *mut libc::c_int).cast(), &mut len, std::ptr::null_mut(), 0) };
            if r == 0 {
                v.max(0) as u32
            } else {
                0
            }
        };
        (read(c"hw.perflevel0.logicalcpu"), read(c"hw.perflevel1.logicalcpu"))
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;
    pub fn cpu_ticks() -> Option<Ticks> {
        None
    }
    pub fn memory() -> Option<Breakdown> {
        None
    }
    pub fn perf_cores() -> (u32, u32) {
        (0, 0)
    }
}

pub use imp::{cpu_ticks, memory, perf_cores};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_split_and_wraparound() {
        let prev = vec![[0, 0, 0, 0], [0, 0, 0, 0]];
        let cur = vec![[50, 50, 0, 0], [0, 0, 100, 0]];
        let l = load_between(&prev, &cur);
        assert_eq!((l.user, l.system, l.idle), (25.0, 25.0, 50.0));
        assert_eq!(l.cores, vec![100.0, 0.0]);
        // counters that wrapped between samples still give a sane delta
        let prev = vec![[u32::MAX - 9, 0, 0, 0]];
        let cur = vec![[10, 0, 20, 0]];
        let l = load_between(&prev, &cur);
        assert_eq!(l.cores, vec![50.0]); // 20 busy of 40 total
        assert_eq!(load_between(&vec![[1, 1, 1, 1]], &vec![[1, 1, 1, 1]]).idle, 0.0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn real_host_numbers_are_plausible() {
        let a = cpu_ticks().expect("cpu ticks");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let b = cpu_ticks().expect("cpu ticks");
        let l = load_between(&a, &b);
        assert!(!l.cores.is_empty());
        assert!((l.user + l.system + l.idle - 100.0).abs() < 0.5, "{l:?}");
        let m = memory().expect("memory");
        assert!(m.used() > 0 && m.free > 0 && m.wired > 0, "{m:?}");
    }
}
