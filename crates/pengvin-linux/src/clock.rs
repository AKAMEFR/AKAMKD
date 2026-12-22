use std::time::Duration;

#[cfg(unix)]
fn read(clock: libc::clockid_t) -> Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid out-pointer; every clock here exists on Linux.
    unsafe { libc::clock_gettime(clock, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

#[cfg(windows)]
mod win_clock {
    use std::cell::Cell;
    use std::sync::OnceLock;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    use windows_sys::Win32::System::Threading::{
        SetWaitableTimerEx, WaitForSingleObject,
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
    };

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateWaitableTimerExW(
            timer_attributes: *const core::ffi::c_void,
            timer_name: *const u16,
            flags: u32,
            desired_access: u32,
        ) -> HANDLE;
    }

    // Windows FILETIME epoch (1601-01-01) to Unix epoch (1970-01-01) in 100ns ticks.
    const WINDOWS_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
    // Spin-wait window for final sub-millisecond frame-pacing accuracy.
    const SPIN_MARGIN: Duration = Duration::from_micros(150);

    struct ThreadTimer(Cell<HANDLE>);

    impl ThreadTimer {
        fn get(&self) -> HANDLE {
            let h = self.0.get();
            if !h.is_null() {
                return h;
            }
            // SAFETY: creates an unnamed high-resolution waitable timer owned by this TLS slot.
            let fresh = unsafe {
                CreateWaitableTimerExW(
                    std::ptr::null(),
                    std::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            };
            self.0.set(fresh);
            fresh
        }
    }

    impl Drop for ThreadTimer {
        fn drop(&mut self) {
            let h = self.0.get();
            if !h.is_null() {
                // SAFETY: `h` was created by `CreateWaitableTimerExW` and is owned uniquely here.
                unsafe { CloseHandle(h) };
            }
        }
    }

    thread_local! {
        static HIGH_RES_TIMER: ThreadTimer = const { ThreadTimer(Cell::new(std::ptr::null_mut())) };
    }

    pub fn qpc_frequency() -> u64 {
        static FREQ: OnceLock<u64> = OnceLock::new();
        *FREQ.get_or_init(|| {
            let mut f: i64 = 0;
            // SAFETY: `f` is a valid out-pointer; QPC never fails on Windows XP+.
            unsafe { QueryPerformanceFrequency(&mut f) };
            (f as u64).max(1)
        })
    }

    pub fn qpc_ticks_to_ns(ticks: u64) -> u64 {
        let freq = qpc_frequency() as u128;
        let t = ticks as u128;
        let secs = t / freq;
        let rem = t % freq;
        ((secs * 1_000_000_000) + (rem * 1_000_000_000) / freq) as u64
    }

    pub fn monotonic() -> Duration {
        let mut ticks: i64 = 0;
        // SAFETY: `ticks` is a valid out-pointer.
        unsafe { QueryPerformanceCounter(&mut ticks) };
        let t = ticks as u128;
        let freq = qpc_frequency() as u128;
        let secs = (t / freq) as u64;
        let nanos = (((t % freq) * 1_000_000_000) / freq) as u32;
        Duration::new(secs, nanos)
    }

    pub fn wall() -> Duration {
        let mut ft = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: `ft` is a valid out-pointer.
        unsafe { GetSystemTimePreciseAsFileTime(&mut ft) };
        let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
        let unix_100ns = ticks.saturating_sub(WINDOWS_TO_UNIX_EPOCH_100NS);
        Duration::new(
            unix_100ns / 10_000_000,
            ((unix_100ns % 10_000_000) * 100) as u32,
        )
    }

    pub fn sleep_until_monotonic(target: Duration) {
        let now = monotonic();
        let Some(rem) = target.checked_sub(now) else {
            return;
        };
        if rem > SPIN_MARGIN {
            let coarse = rem - SPIN_MARGIN;
            HIGH_RES_TIMER.with(|slot| {
                let handle = slot.get();
                if handle.is_null() {
                    std::thread::sleep(coarse);
                    return;
                }
                let due_100ns = -((coarse.as_nanos() / 100).max(1) as i64);
                // SAFETY: `handle` is a valid TLS waitable timer handle.
                unsafe {
                    let ok = SetWaitableTimerEx(
                        handle,
                        &due_100ns,
                        0,
                        None,
                        std::ptr::null(),
                        std::ptr::null(),
                        0,
                    );
                    if ok != 0 {
                        WaitForSingleObject(handle, INFINITE);
                    } else {
                        std::thread::sleep(coarse);
                    }
                }
            });
        }
        while monotonic() < target {
            std::hint::spin_loop();
        }
    }
}

/// Converts raw `VK_TIME_DOMAIN_QUERY_PERFORMANCE_COUNTER_KHR` ticks into nanoseconds.
/// On Unix, Vulkan calibrated timestamps already use nanosecond domains, so this returns `ticks`.
pub fn qpc_ticks_to_ns(ticks: u64) -> u64 {
    #[cfg(unix)]
    {
        ticks
    }
    #[cfg(windows)]
    {
        win_clock::qpc_ticks_to_ns(ticks)
    }
}

pub fn monotonic() -> Duration {
    #[cfg(unix)]
    {
        read(libc::CLOCK_MONOTONIC)
    }
    #[cfg(windows)]
    {
        win_clock::monotonic()
    }
}

pub fn monotonic_raw() -> Duration {
    #[cfg(unix)]
    {
        read(libc::CLOCK_MONOTONIC_RAW)
    }
    #[cfg(windows)]
    {
        // Windows QPC is invariant TSC-backed and already monotonic raw.
        win_clock::monotonic()
    }
}

pub fn wall() -> Duration {
    #[cfg(unix)]
    {
        read(libc::CLOCK_REALTIME)
    }
    #[cfg(windows)]
    {
        win_clock::wall()
    }
}

#[cfg(unix)]
pub(crate) fn timespec(at: Duration) -> libc::timespec {
    libc::timespec {
        tv_sec: at.as_secs() as libc::time_t,
        tv_nsec: at.subsec_nanos() as libc::c_long,
    }
}

/// When a wait or sleep ends: never, or at an absolute time on [`monotonic`] or [`wall`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deadline {
    Never,
    Monotonic(Duration),
    Realtime(Duration),
}

/// Sleeps until `deadline`, through signals; [`Deadline::Never`] never returns.
pub fn sleep_until(deadline: Deadline) {
    #[cfg(unix)]
    {
        let (clock, at) = match deadline {
            Deadline::Never => loop {
                sleep(Duration::from_secs(3_600));
            },
            Deadline::Monotonic(at) => (libc::CLOCK_MONOTONIC, at),
            Deadline::Realtime(at) => (libc::CLOCK_REALTIME, at),
        };
        let ts = timespec(at);
        loop {
            // SAFETY: `ts` is a valid absolute time on `clock`.
            let rc = unsafe {
                libc::clock_nanosleep(clock, libc::TIMER_ABSTIME, &ts, std::ptr::null_mut())
            };
            if rc != libc::EINTR {
                return;
            }
        }
    }
    #[cfg(windows)]
    {
        match deadline {
            Deadline::Never => loop {
                std::thread::sleep(Duration::from_secs(3_600));
            },
            Deadline::Monotonic(at) => win_clock::sleep_until_monotonic(at),
            Deadline::Realtime(at) => {
                let now = wall();
                if let Some(rem) = at.checked_sub(now) {
                    win_clock::sleep_until_monotonic(monotonic().saturating_add(rem));
                }
            }
        }
    }
}

pub fn sleep(span: Duration) {
    sleep_until(Deadline::Monotonic(monotonic().saturating_add(span)));
}
