//! Windows low-latency gaming runtime optimizer for AKAMKD.
//!
//! Eliminates Windows default 15.6 ms timer jitter, prevents Windows 11 EcoQoS
//! / Efficiency Mode throttling on hybrid Intel P+E CPUs, raises the process
//! priority class, and registers hot render/pacing threads with Windows MMCSS
//! `"Games"` scheduling.

/// RAII guard for process-wide Windows gaming optimizations.
pub struct GamingBoostGuard {
    #[cfg(windows)]
    timer_period_ms: Option<u32>,
}

impl GamingBoostGuard {
    /// Activates low-latency Windows gaming optimizations for the current process.
    /// On non-Windows platforms this is a zero-cost no-op.
    pub fn enter() -> Self {
        #[cfg(windows)]
        {
            win::apply_process_boost()
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }
}

#[cfg(windows)]
impl Drop for GamingBoostGuard {
    fn drop(&mut self) {
        if let Some(ms) = self.timer_period_ms.take() {
            win::end_timer_period(ms);
        }
    }
}

/// RAII guard registering the current thread with Windows MMCSS `"Games"`
/// (Multimedia Class Scheduler Service) so the OS scheduler prioritizes frame
/// submission, shader pacing, and Reflex sleep over background tasks.
pub struct MmcssGamesThreadGuard {
    #[cfg(windows)]
    handle: *mut core::ffi::c_void,
}

impl MmcssGamesThreadGuard {
    pub fn enter() -> Self {
        #[cfg(windows)]
        {
            Self {
                handle: win::register_mmcss_games(),
            }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }
}

#[cfg(windows)]
impl Drop for MmcssGamesThreadGuard {
    fn drop(&mut self) {
        win::unregister_mmcss_games(self.handle);
    }
}

#[cfg(windows)]
mod win {
    use core::ffi::c_void;

    use super::GamingBoostGuard;

    const HIGH_PRIORITY_CLASS: u32 = 0x0000_0080;
    const PROCESS_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
    const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;
    const PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION: u32 = 0x4;
    const PROCESS_INFORMATION_POWER_THROTTLING: i32 = 4;

    #[repr(C)]
    struct ProcessPowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn SetPriorityClass(process: *mut c_void, priority_class: u32) -> i32;
        fn SetProcessInformation(
            process: *mut c_void,
            info_class: i32,
            info: *const c_void,
            info_size: u32,
        ) -> i32;
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const i8) -> *const c_void;
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(period: u32) -> u32;
        fn timeEndPeriod(period: u32) -> u32;
    }

    pub fn apply_process_boost() -> GamingBoostGuard {
        let proc = unsafe { GetCurrentProcess() };

        // 1. High process priority for tight frame pacing and minimal input latency.
        unsafe {
            let _ = SetPriorityClass(proc, HIGH_PRIORITY_CLASS);
        }

        // 2. Disable Windows 11 EcoQoS / Efficiency Mode throttling & timer coalescing.
        let throttling = ProcessPowerThrottlingState {
            version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            control_mask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            state_mask: 0,
        };
        unsafe {
            let _ = SetProcessInformation(
                proc,
                PROCESS_INFORMATION_POWER_THROTTLING,
                (&throttling as *const ProcessPowerThrottlingState).cast(),
                core::mem::size_of::<ProcessPowerThrottlingState>() as u32,
            );
        }

        // 3. Request 1 ms multimedia timer period + optional 0.5 ms NT timer resolution.
        let timer_period_ms = if unsafe { timeBeginPeriod(1) } == 0 {
            Some(1)
        } else {
            None
        };
        request_half_ms_nt_timer();

        GamingBoostGuard { timer_period_ms }
    }

    fn request_half_ms_nt_timer() {
        type NtSetTimerResolutionFn =
            unsafe extern "system" fn(u32, u8, *mut u32) -> i32;
        let ntdll_w: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        unsafe {
            let module = GetModuleHandleW(ntdll_w.as_ptr());
            if module.is_null() {
                return;
            }
            let sym = GetProcAddress(module, c"NtSetTimerResolution".as_ptr());
            if sym.is_null() {
                return;
            }
            let f: NtSetTimerResolutionFn = core::mem::transmute(sym);
            let mut current = 0u32;
            // 5000 * 100ns = 0.5 ms timer granularity for ultra-low frame pacing jitter.
            let _ = f(5000, 1, &mut current);
        }
    }

    pub fn end_timer_period(ms: u32) {
        unsafe {
            let _ = timeEndPeriod(ms);
        }
    }

    pub fn register_mmcss_games() -> *mut c_void {
        type AvSetMmThreadCharacteristicsWFn =
            unsafe extern "system" fn(*const u16, *mut u32) -> *mut c_void;
        let dll_w: Vec<u16> = "avrt.dll\0".encode_utf16().collect();
        let task_w: Vec<u16> = "Games\0".encode_utf16().collect();
        unsafe {
            let module = LoadLibraryW(dll_w.as_ptr());
            if module.is_null() {
                return core::ptr::null_mut();
            }
            let sym = GetProcAddress(module, c"AvSetMmThreadCharacteristicsW".as_ptr());
            if sym.is_null() {
                return core::ptr::null_mut();
            }
            let f: AvSetMmThreadCharacteristicsWFn = core::mem::transmute(sym);
            let mut task_index = 0u32;
            f(task_w.as_ptr(), &mut task_index)
        }
    }

    pub fn unregister_mmcss_games(handle: *mut c_void) {
        if handle.is_null() {
            return;
        }
        type AvRevertMmThreadCharacteristicsFn =
            unsafe extern "system" fn(*mut c_void) -> i32;
        let dll_w: Vec<u16> = "avrt.dll\0".encode_utf16().collect();
        unsafe {
            let module = GetModuleHandleW(dll_w.as_ptr());
            if module.is_null() {
                return;
            }
            let sym = GetProcAddress(module, c"AvRevertMmThreadCharacteristics".as_ptr());
            if sym.is_null() {
                return;
            }
            let f: AvRevertMmThreadCharacteristicsFn = core::mem::transmute(sym);
            let _ = f(handle);
        }
    }
}
