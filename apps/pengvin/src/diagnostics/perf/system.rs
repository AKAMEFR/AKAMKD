#[cfg(unix)]
use std::fs;

use pengvin_core::diagnostics::perf::Memory;
use pengvin_core::diagnostics::perf::shared::{GAUGES, Gauge};

const MIB: u64 = 1 << 20;

#[derive(Default)]
pub struct Sampler {
    pid: Option<u32>,
    faults: Option<u64>,
    cpu: Option<(u64, u64)>,
    ticks: u64,
}

#[cfg(unix)]
fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|line| line.strip_prefix(name)?.split_whitespace().next())
}

#[cfg(unix)]
fn kib(text: &str, name: &str) -> Option<u32> {
    Some((field(text, name)?.parse::<u64>().ok()? / 1024).min(u64::from(u32::MAX)) as u32)
}

#[cfg(unix)]
fn stall(path: &str) -> Option<f32> {
    let text = fs::read_to_string(path).ok()?;
    text.strip_prefix("some avg10=")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn mib(bytes: u64) -> u32 {
    (bytes / MIB).min(u64::from(u32::MAX)) as u32
}

#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;

    pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[repr(C)]
    pub struct MemoryStatusEx {
        pub length: u32,
        pub memory_load: u32,
        pub total_phys: u64,
        pub avail_phys: u64,
        pub total_page_file: u64,
        pub avail_page_file: u64,
        pub total_virtual: u64,
        pub avail_virtual: u64,
        pub avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct ProcessMemoryCounters {
        pub cb: u32,
        pub page_fault_count: u32,
        pub peak_working_set_size: usize,
        pub working_set_size: usize,
        pub quota_peak_paged_pool_usage: usize,
        pub quota_paged_pool_usage: usize,
        pub quota_peak_non_paged_pool_usage: usize,
        pub quota_non_paged_pool_usage: usize,
        pub pagefile_usage: usize,
        pub peak_pagefile_usage: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct FileTime {
        pub low: u32,
        pub high: u32,
    }

    impl FileTime {
        pub fn to_100ns(self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
        pub fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
        pub fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
        pub fn GetProcessTimes(
            process: *mut c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }

    pub fn available_ram_bytes() -> Option<u64> {
        let mut status = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        (ok != 0).then_some(status.avail_phys)
    }

    pub struct ProcSample {
        pub rss_bytes: u64,
        pub pagefile_bytes: u64,
        pub page_faults: u64,
        pub cpu_100ns: Option<u64>,
    }

    pub fn sample_process(pid: u32) -> Option<ProcSample> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut mem = ProcessMemoryCounters {
            cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
            ..Default::default()
        };
        let mem_ok = unsafe { K32GetProcessMemoryInfo(handle, &mut mem, mem.cb) } != 0;
        let (mut c, mut e, mut k, mut u) = (
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
        );
        let time_ok = unsafe { GetProcessTimes(handle, &mut c, &mut e, &mut k, &mut u) } != 0;
        unsafe { CloseHandle(handle) };
        if !mem_ok && !time_ok {
            return None;
        }
        Some(ProcSample {
            rss_bytes: if mem_ok { mem.working_set_size as u64 } else { 0 },
            pagefile_bytes: if mem_ok { mem.pagefile_usage as u64 } else { 0 },
            page_faults: if mem_ok { u64::from(mem.page_fault_count) } else { 0 },
            cpu_100ns: time_ok.then(|| k.to_100ns().saturating_add(u.to_100ns())),
        })
    }
}

impl Sampler {
    pub fn watch(&mut self, pid: u32) {
        #[cfg(unix)]
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
        #[cfg(windows)]
        let ticks = 10_000_000u64; // Windows FILETIME is 100ns ticks (10M ticks/s).
        *self = Self {
            pid: Some(pid),
            ticks,
            ..Self::default()
        };
    }

    pub fn read(&mut self, at: u32, now_ns: u64, gauges: Option<[u64; GAUGES]>) -> Memory {
        #[cfg(unix)]
        let mut memory = {
            let mut memory = Memory {
                at,
                stall_percent: stall("/proc/pressure/memory"),
                io_stall_percent: stall("/proc/pressure/io"),
                available_mib: fs::read_to_string("/proc/meminfo")
                    .ok()
                    .and_then(|text| kib(&text, "MemAvailable:")),
                ..Memory::default()
            };
            if let Some(pid) = self.pid {
                if let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) {
                    memory.rss_mib = kib(&status, "VmRSS:");
                    memory.swap_mib = kib(&status, "VmSwap:");
                }
                if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
                    && let Some((_, rest)) = stat.rsplit_once(") ")
                {
                    let mut fields = rest.split_whitespace();
                    let faults = fields.nth(9).and_then(|value| value.parse::<u64>().ok());
                    let user = fields.nth(1).and_then(|value| value.parse::<u64>().ok());
                    let system = fields.next().and_then(|value| value.parse::<u64>().ok());
                    if let Some(faults) = faults {
                        memory.major_faults = self.faults.replace(faults).map(|before| {
                            faults.saturating_sub(before).min(u64::from(u32::MAX)) as u32
                        });
                    }
                    if let (Some(user), Some(system)) = (user, system) {
                        let spent = user + system;
                        if let Some((before, then_ns)) = self.cpu.replace((spent, now_ns))
                            && now_ns > then_ns
                        {
                            let seconds = (now_ns - then_ns) as f64 * 1e-9;
                            let used = spent.saturating_sub(before) as f64 / self.ticks as f64;
                            memory.cpu_percent = Some((used / seconds * 1000.0).round() as f32 / 10.0);
                        }
                    }
                }
            }
            memory
        };

        #[cfg(windows)]
        let mut memory = {
            let mut memory = Memory {
                at,
                available_mib: win32::available_ram_bytes().map(mib),
                ..Memory::default()
            };
            if let Some(pid) = self.pid
                && let Some(sample) = win32::sample_process(pid)
            {
                if sample.rss_bytes != 0 {
                    memory.rss_mib = Some(mib(sample.rss_bytes));
                }
                if sample.pagefile_bytes != 0 {
                    memory.swap_mib = Some(mib(sample.pagefile_bytes));
                }
                memory.major_faults = self.faults.replace(sample.page_faults).map(|before| {
                    sample.page_faults.saturating_sub(before).min(u64::from(u32::MAX)) as u32
                });
                if let Some(spent) = sample.cpu_100ns
                    && let Some((before, then_ns)) = self.cpu.replace((spent, now_ns))
                    && now_ns > then_ns
                {
                    let seconds = (now_ns - then_ns) as f64 * 1e-9;
                    let used = spent.saturating_sub(before) as f64 / self.ticks as f64;
                    memory.cpu_percent = Some((used / seconds * 1000.0).round() as f32 / 10.0);
                }
            }
            memory
        };

        if let Some(gauges) = gauges {
            let gauge = |which: Gauge| gauges[which as usize];
            if gauge(Gauge::VramTotal) != 0 {
                memory.vram_mib = Some(mib(gauge(Gauge::VramUsed)));
                memory.vram_total_mib = Some(mib(gauge(Gauge::VramTotal)));
                memory.evicted_mib = Some(mib(gauge(Gauge::Evicted)));
            }
            if gauge(Gauge::GttTotal) != 0 {
                memory.gtt_mib = Some(mib(gauge(Gauge::GttUsed)));
                memory.gtt_total_mib = Some(mib(gauge(Gauge::GttTotal)));
            }
            memory.pager_mib = Some(mib(gauge(Gauge::PagerBytes)));
            memory.pager_skips = Some(gauge(Gauge::PagerSkips).min(u64::from(u32::MAX)) as u32);
        }
        memory
    }
}
