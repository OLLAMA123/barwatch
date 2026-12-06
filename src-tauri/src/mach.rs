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

    /// Byte counters of the interfaces `keep` accepts, read with one `NET_RT_IFLIST2` sysctl.
    /// sysinfo reads the same table, then one more sysctl per interface (tunnels included) and
    /// `getifaddrs` for addresses nobody asks for between dashboard visits: about 1 ms against
    /// 0.1 ms here.
    #[derive(Default)]
    pub struct NetBytes {
        buf: Vec<u8>,
        /// Interface index to (counted, bytes in, bytes out at the previous read). macOS never
        /// reuses an index while it is up, so each name is looked up once.
        seen: std::collections::HashMap<u16, (bool, u64, u64)>,
        live: Vec<u16>,
    }

    impl NetBytes {
        /// (received, sent) since the previous call; 0 for an interface seen the first time.
        pub fn delta(&mut self, keep: fn(&str) -> bool) -> (u64, u64) {
            // SAFETY: `sysctl` writes at most `len` bytes into `buf` (null only asks for the size).
            let iflist = |buf: *mut u8, len: &mut usize| unsafe {
                let mut mib = [libc::CTL_NET, libc::PF_ROUTE, 0, 0, libc::NET_RT_IFLIST2, 0];
                libc::sysctl(mib.as_mut_ptr(), mib.len() as _, buf.cast(), len, std::ptr::null_mut(), 0) == 0
            };
            let mut len = self.buf.len();
            if !iflist(self.buf.as_mut_ptr(), &mut len) {
                // Too small (or empty on the first call): ask for the size, with room to grow.
                let asked = iflist(std::ptr::null_mut(), &mut len);
                self.buf.resize(len + len / 4 + 256, 0);
                len = self.buf.len();
                if !asked || !iflist(self.buf.as_mut_ptr(), &mut len) {
                    return (0, 0);
                }
            }
            let (mut down, mut up, mut at) = (0u64, 0u64, 0usize);
            self.live.clear();
            while at + std::mem::size_of::<libc::if_msghdr>() <= len {
                // SAFETY: the kernel wrote whole messages; reads stay inside `len` and are unaligned-safe.
                let h: libc::if_msghdr = unsafe { std::ptr::read_unaligned(self.buf.as_ptr().add(at).cast()) };
                let next = at + (h.ifm_msglen as usize).max(1);
                if h.ifm_type == libc::RTM_IFINFO2 as u8 && next <= len && h.ifm_msglen as usize >= std::mem::size_of::<libc::if_msghdr2>()
                {
                    // SAFETY: the length check above covers the whole struct.
                    let m: libc::if_msghdr2 = unsafe { std::ptr::read_unaligned(self.buf.as_ptr().add(at).cast()) };
                    let (idx, rx, tx) = (m.ifm_index, m.ifm_data.ifi_ibytes, m.ifm_data.ifi_obytes);
                    let e = self.seen.entry(idx).or_insert_with(|| {
                        let mut name = [0 as libc::c_char; libc::IF_NAMESIZE];
                        // SAFETY: `name` is IF_NAMESIZE bytes, as if_indextoname requires.
                        let p = unsafe { libc::if_indextoname(idx as _, name.as_mut_ptr()) };
                        // SAFETY: on success `p` is the NUL-terminated `name`.
                        let counted = !p.is_null() && unsafe { std::ffi::CStr::from_ptr(p) }.to_str().is_ok_and(keep);
                        (counted, rx, tx)
                    });
                    if e.0 {
                        down += rx.saturating_sub(e.1);
                        up += tx.saturating_sub(e.2);
                    }
                    (e.1, e.2) = (rx, tx);
                    self.live.push(idx);
                }
                at = next;
            }
            if self.live.len() != self.seen.len() {
                self.seen.retain(|i, _| self.live.contains(i));
            }
            (down, up)
        }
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
    #[derive(Default)]
    pub struct NetBytes;
    impl NetBytes {
        pub fn delta(&mut self, _: fn(&str) -> bool) -> (u64, u64) {
            (0, 0)
        }
    }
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

pub use imp::{cpu_ticks, memory, perf_cores, NetBytes};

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

    #[cfg(target_os = "macos")]
    #[test]
    fn net_bytes_count_loopback_traffic() {
        let mut n = NetBytes::default();
        let sys = || sysinfo::Networks::new_with_refreshed_list().unwrap();
        let (mut nets, keep): (_, fn(&str) -> bool) = (sys(), |n| n == "lo0");
        n.delta(|n| n == "lo0");
        let (a, b) = (std::net::UdpSocket::bind("127.0.0.1:0").unwrap(), std::net::UdpSocket::bind("127.0.0.1:0").unwrap());
        for _ in 0..100 {
            a.send_to(&[0u8; 1000], b.local_addr().unwrap()).unwrap();
        }
        let (down, up) = n.delta(|n| n == "lo0");
        nets.refresh(true);
        let theirs: u64 = nets.iter().filter(|(k, _)| keep(&k.to_string_lossy())).map(|(_, d)| d.total_received()).sum();
        assert!(down >= 100_000 && up >= 100_000, "{down} {up}");
        assert!(theirs >= down, "sysinfo total {theirs}");
    }
}
