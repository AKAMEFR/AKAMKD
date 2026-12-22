use std::ffi::CStr;
use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[cfg(unix)]
use std::fs::File;
#[cfg(unix)]
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

/// The calling thread's OS thread id. Async-signal-safe on Unix.
pub fn tid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: `gettid` takes no arguments and cannot fail.
        unsafe { libc::syscall(libc::SYS_gettid) as u32 }
    }
    #[cfg(windows)]
    {
        // SAFETY: `GetCurrentThreadId` takes no arguments and cannot fail.
        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
    }
}

pub fn process_barrier() -> bool {
    #[cfg(unix)]
    {
        const PRIVATE_EXPEDITED: libc::c_int = 1 << 3;
        const REGISTER_PRIVATE_EXPEDITED: libc::c_int = 1 << 4;
        static REGISTERED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| unsafe {
            libc::syscall(libc::SYS_membarrier, REGISTER_PRIVATE_EXPEDITED, 0, 0) == 0
        });
        *REGISTERED && unsafe { libc::syscall(libc::SYS_membarrier, PRIVATE_EXPEDITED, 0, 0) == 0 }
    }
    #[cfg(windows)]
    {
        // SAFETY: `FlushProcessWriteBuffers` issues a process-wide memory barrier across all cores.
        unsafe { windows_sys::Win32::System::Threading::FlushProcessWriteBuffers() };
        true
    }
}

pub fn page_size() -> usize {
    #[cfg(unix)]
    {
        // SAFETY: `sysconf` takes an integer name and reads nothing else.
        unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
    }
    #[cfg(windows)]
    {
        static PAGE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *PAGE.get_or_init(|| {
            use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
            // SAFETY: `SYSTEM_INFO` is plain C data written by `GetSystemInfo`.
            let mut info: SYSTEM_INFO = unsafe { std::mem::zeroed() };
            unsafe { GetSystemInfo(&mut info) };
            (info.dwPageSize as usize).max(4096)
        })
    }
}

pub fn uid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: no arguments; cannot fail.
        unsafe { libc::getuid() }
    }
    #[cfg(windows)]
    {
        0
    }
}

pub fn euid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: no arguments; cannot fail.
        unsafe { libc::geteuid() }
    }
    #[cfg(windows)]
    {
        0
    }
}

pub fn egid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: no arguments; cannot fail.
        unsafe { libc::getegid() }
    }
    #[cfg(windows)]
    {
        0
    }
}

/// A CPU mask: bit `c % 64` of word `c / 64` for CPU `c`.
#[cfg(unix)]
pub type CpuMask = [u64; libc::CPU_SETSIZE as usize / 64];
#[cfg(windows)]
pub type CpuMask = [u64; 16];

pub fn affinity(tid: i32) -> io::Result<CpuMask> {
    #[cfg(unix)]
    {
        let mut mask: CpuMask = [0; _];
        // SAFETY: the kernel writes at most `size_of_val(&mask)` bytes into our local `mask`.
        if unsafe { libc::sched_getaffinity(tid, size_of_val(&mask), mask.as_mut_ptr().cast()) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(mask)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};
        let _ = tid;
        let mut proc_mask: usize = 0;
        let mut sys_mask: usize = 0;
        // SAFETY: both out-pointers are valid locals.
        let ok = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut proc_mask, &mut sys_mask) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut mask: CpuMask = [0; 16];
        mask[0] = proc_mask as u64;
        Ok(mask)
    }
}

pub fn set_affinity(tid: i32, mask: &CpuMask) -> io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: the kernel reads `size_of_val(mask)` bytes from the borrowed `mask`.
        if unsafe { libc::sched_setaffinity(tid, size_of_val(mask), mask.as_ptr().cast()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, OpenThread, SetThreadAffinityMask, THREAD_SET_INFORMATION,
        };
        let bits = mask[0] as usize;
        if bits == 0 {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        // SAFETY: thread handle is either pseudo-handle or opened and closed in this scope.
        unsafe {
            let (handle, owned) = if tid == 0 || tid as u32 == self::tid() {
                (GetCurrentThread(), false)
            } else {
                let h = OpenThread(THREAD_SET_INFORMATION, 0, tid as u32);
                if h.is_null() {
                    return Err(io::Error::last_os_error());
                }
                (h, true)
            };
            let prev = SetThreadAffinityMask(handle, bits);
            if owned {
                CloseHandle(handle);
            }
            if prev == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

pub fn priority(tid: u32) -> io::Result<i32> {
    #[cfg(unix)]
    {
        // SAFETY: integer arguments only; errno is cleared first so a nice of -1 is told apart
        // from a failure, as getpriority(2) prescribes.
        let nice = unsafe {
            *libc::__errno_location() = 0;
            libc::getpriority(libc::PRIO_PROCESS, tid)
        };
        let error = io::Error::last_os_error();
        if nice == -1 && error.raw_os_error().is_some_and(|code| code != 0) {
            return Err(error);
        }
        Ok(nice)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, GetThreadPriority, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
        };
        const THREAD_PRIORITY_ERROR_RETURN: i32 = i32::MAX;
        // SAFETY: handle lifecycle is scoped to this call.
        let prio = unsafe {
            let (handle, owned) = if tid == 0 || tid == self::tid() {
                (GetCurrentThread(), false)
            } else {
                let h = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
                if h.is_null() {
                    return Err(io::Error::last_os_error());
                }
                (h, true)
            };
            let p = GetThreadPriority(handle);
            if owned {
                CloseHandle(handle);
            }
            p
        };
        if prio == THREAD_PRIORITY_ERROR_RETURN {
            return Err(io::Error::last_os_error());
        }
        // Map Win32 thread priority (-15..+15) inversely to Linux nice (-20..+19).
        Ok((-prio * 5).clamp(-20, 19))
    }
}

pub fn set_priority(tid: u32, nice: i32) -> io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: integer arguments only.
        if unsafe { libc::setpriority(libc::PRIO_PROCESS, tid, nice) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, OpenThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
            THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_LOWEST,
            THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL, THREAD_SET_LIMITED_INFORMATION,
        };
        let win_prio = match nice {
            i32::MIN..=-15 => THREAD_PRIORITY_TIME_CRITICAL,
            -14..=-8 => THREAD_PRIORITY_HIGHEST,
            -7..=-1 => THREAD_PRIORITY_ABOVE_NORMAL,
            0 => THREAD_PRIORITY_NORMAL,
            1..=9 => THREAD_PRIORITY_BELOW_NORMAL,
            _ => THREAD_PRIORITY_LOWEST,
        };
        // SAFETY: handle lifecycle is scoped to this call.
        unsafe {
            let (handle, owned) = if tid == 0 || tid == self::tid() {
                (GetCurrentThread(), false)
            } else {
                let h = OpenThread(THREAD_SET_LIMITED_INFORMATION, 0, tid);
                if h.is_null() {
                    return Err(io::Error::last_os_error());
                }
                (h, true)
            };
            let ok = SetThreadPriority(handle, win_prio);
            if owned {
                CloseHandle(handle);
            }
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
pub fn rlimit(resource: libc::__rlimit_resource_t) -> io::Result<(u64, u64)> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: the kernel writes one `rlimit` into our local.
    if unsafe { libc::getrlimit(resource, &mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((limit.rlim_cur, limit.rlim_max))
}

pub fn timer_slack() -> io::Result<u64> {
    #[cfg(unix)]
    {
        // SAFETY: integer arguments only.
        let slack = unsafe { libc::prctl(libc::PR_GET_TIMERSLACK, 0, 0, 0, 0) };
        if slack < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(slack as u64)
    }
    #[cfg(windows)]
    {
        Ok(0)
    }
}

pub fn set_timer_slack(ns: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: integer arguments only.
        if unsafe { libc::prctl(libc::PR_SET_TIMERSLACK, ns as libc::c_ulong, 0, 0, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = ns;
        Ok(())
    }
}

#[expect(clippy::undocumented_unsafe_blocks)]
pub fn set_fair_slice(tid: u32, slice_ns: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        let size = size_of::<libc::sched_attr>() as u32;
        let mut attr = libc::sched_attr {
            size,
            sched_policy: 0,
            sched_flags: 0,
            sched_nice: 0,
            sched_priority: 0,
            sched_runtime: 0,
            sched_deadline: 0,
            sched_period: 0,
        };
        if unsafe { libc::syscall(libc::SYS_sched_getattr, tid, &mut attr, size, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if !matches!(
            attr.sched_policy as i32,
            libc::SCHED_OTHER | libc::SCHED_BATCH
        ) || attr.sched_runtime == slice_ns
        {
            return Ok(());
        }
        attr.size = size;
        attr.sched_flags &= libc::SCHED_FLAG_RESET_ON_FORK as u64;
        attr.sched_runtime = slice_ns;
        if unsafe { libc::syscall(libc::SYS_sched_setattr, tid, &attr, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = (tid, slice_ns);
        Ok(())
    }
}

/// Names the calling thread.
pub fn set_thread_name(name: &CStr) -> io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: our own pthread, and a NUL-terminated name the kernel only reads.
        match unsafe { libc::pthread_setname_np(libc::pthread_self(), name.as_ptr()) } {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadDescription};
        let utf16: Vec<u16> = name
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `utf16` is NUL-terminated and live across the call.
        let hr = unsafe { SetThreadDescription(GetCurrentThread(), utf16.as_ptr()) };
        if hr < 0 {
            Err(io::Error::from_raw_os_error(hr))
        } else {
            Ok(())
        }
    }
}

/// Leaves the process's user and network namespaces for new ones of its own.
pub fn unshare_user_net() -> io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: integer flags only; these two touch no memory, fd or filesystem state of ours.
        if unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

pub fn succeeds_in_child(attempt: impl FnOnce() -> bool) -> io::Result<bool> {
    #[cfg(unix)]
    {
        let child = unsafe { libc::fork() };
        if child == 0 {
            let failed = !attempt();
            unsafe { libc::_exit(failed.into()) };
        }
        if child < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut status = 0;
        while unsafe { libc::waitpid(child, &mut status, 0) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0)
    }
    #[cfg(windows)]
    {
        Ok(attempt())
    }
}

pub fn refuse_ip_sockets() -> io::Result<()> {
    #[cfg(unix)]
    {
        use libc::{BPF_ABS, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W};
        const X86_64: u32 = 0xc000_003e;
        const X32: u32 = 0x4000_0000;
        let op = |code: u32, k: u32, jt: u8, jf: u8| libc::sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        };
        let load = |offset: usize| op(BPF_LD | BPF_W | BPF_ABS, offset as u32, 0, 0);
        let equal = |k: u32, jt, jf| op(BPF_JMP | BPF_JEQ | BPF_K, k, jt, jf);
        let mut filter = [
            load(std::mem::offset_of!(libc::seccomp_data, arch)),
            equal(X86_64, 0, 7),
            load(std::mem::offset_of!(libc::seccomp_data, nr)),
            op(BPF_JMP | BPF_JGE | BPF_K, X32, 5, 0),
            equal(libc::SYS_io_uring_setup as u32, 4, 0),
            equal(libc::SYS_socket as u32, 0, 4),
            load(std::mem::offset_of!(libc::seccomp_data, args)),
            equal(libc::AF_UNIX as u32, 2, 0),
            equal(libc::AF_NETLINK as u32, 1, 0),
            op(
                BPF_RET | BPF_K,
                libc::SECCOMP_RET_ERRNO | libc::ENETDOWN as u32,
                0,
                0,
            ),
            op(BPF_RET | BPF_K, libc::SECCOMP_RET_ALLOW, 0, 0),
        ];
        let program = libc::sock_fprog {
            len: filter.len() as u16,
            filter: filter.as_mut_ptr(),
        };
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0
            || unsafe {
                libc::syscall(
                    libc::SYS_seccomp,
                    libc::SECCOMP_SET_MODE_FILTER,
                    0,
                    &raw const program,
                )
            } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        Ok(())
    }
}

pub fn ip_sockets_refused() -> bool {
    #[cfg(unix)]
    {
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
        if fd < 0 {
            return io::Error::last_os_error().raw_os_error() == Some(libc::ENETDOWN);
        }
        unsafe { libc::close(fd) };
        false
    }
    #[cfg(windows)]
    {
        false
    }
}

pub fn stack() -> io::Result<Range<usize>> {
    #[cfg(unix)]
    {
        let mut address: *mut libc::c_void = std::ptr::null_mut();
        let mut size = 0usize;
        // SAFETY: the attribute is a local the first call initialises and the last destroys; the
        // stack's address and size are written into locals of ours. Nothing is dereferenced.
        let code = unsafe {
            let mut attr: libc::pthread_attr_t = std::mem::zeroed();
            match libc::pthread_getattr_np(libc::pthread_self(), &mut attr) {
                0 => {
                    let code = libc::pthread_attr_getstack(&attr, &mut address, &mut size);
                    libc::pthread_attr_destroy(&mut attr);
                    code
                }
                code => code,
            }
        };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        let low = address as usize;
        Ok(low..low.saturating_add(size))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits;
        let mut low: usize = 0;
        let mut high: usize = 0;
        // SAFETY: `low` and `high` are valid out-pointers.
        unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
        Ok(low..high)
    }
}

/// Creates an anonymous pagefile-backed Win32 section handle (Windows equivalent of `memfd`),
/// suitable for `MapViewOfFile` and `VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_WIN32_BIT` (`show_from_host`).
#[cfg(windows)]
pub fn shared_section(bytes: usize) -> io::Result<*mut core::ffi::c_void> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, PAGE_READWRITE};
    let size = bytes.max(1) as u64;
    let hi = (size >> 32) as u32;
    let lo = (size & 0xFFFF_FFFF) as u32;
    // SAFETY: `INVALID_HANDLE_VALUE` allocates an anonymous pagefile-backed section.
    let handle = unsafe {
        CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            std::ptr::null(),
            PAGE_READWRITE,
            hi,
            lo,
            std::ptr::null(),
        )
    };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(handle)
}

#[cfg(unix)]
pub fn memfd(name: &CStr, flags: libc::c_uint, bytes: usize) -> io::Result<File> {
    // SAFETY: `name` is NUL-terminated and `memfd_create` reads nothing else; the fd it returns,
    // once it is one, is new and owned by nothing else.
    let fd = unsafe {
        let fd = libc::memfd_create(name.as_ptr(), flags);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        OwnedFd::from_raw_fd(fd)
    };
    let file = File::from(fd);
    file.set_len(bytes as u64)?;
    Ok(file)
}

/// Copies our own memory at `at` into `into` through the kernel, which refuses what
/// is not mapped readable instead of faulting. Says how many bytes it copied.
pub fn read_own(at: usize, into: &mut [u8]) -> io::Result<usize> {
    #[cfg(unix)]
    {
        let local = libc::iovec {
            iov_base: into.as_mut_ptr().cast(),
            iov_len: into.len(),
        };
        let remote = libc::iovec {
            iov_base: at as *mut libc::c_void,
            iov_len: into.len(),
        };
        // SAFETY: the kernel writes at most `into.len()` bytes into the borrowed `into`; the remote
        // side is only read, by the kernel, which checks it and fails rather than fault.
        let read = unsafe { libc::process_vm_readv(libc::getpid(), &local, 1, &remote, 1, 0) };
        if read < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(read as usize)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut read: usize = 0;
        // SAFETY: `ReadProcessMemory` safely validates `at` in kernel mode without faulting.
        let ok = unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                at as *const core::ffi::c_void,
                into.as_mut_ptr().cast(),
                into.len(),
                &mut read,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(read)
    }
}

pub fn write_profile() {
    #[cfg(profile_generate)]
    {
        unsafe extern "C" {
            fn __llvm_profile_write_file() -> libc::c_int;
        }
        unsafe { __llvm_profile_write_file() };
    }
}

static EXIT_FLUSH: AtomicUsize = AtomicUsize::new(0);
static ATEXIT_INSTALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn atexit_flush() {
    flush_before_exit();
}

fn install_atexit() {
    if !ATEXIT_INSTALLED.swap(true, Ordering::AcqRel) {
        // SAFETY: `atexit_flush` is a plain `extern "C" fn()` with `'static` lifetime.
        unsafe { libc::atexit(atexit_flush) };
    }
}

/// Ensures [`flush_before_exit`] runs on `std::process::exit` / C `exit()`.
pub(crate) fn ensure_exit_flush() {
    install_atexit();
}

/// Registers a callback that drains buffered logs before [`exit_now`], [`abort_now`], `exec`,
/// and any `std::process::exit` / C `exit()` (via `libc::atexit`).
pub fn register_exit_flush(f: fn()) {
    EXIT_FLUSH.store(f as usize, Ordering::Release);
    install_atexit();
}

/// Stops any active hidraw rumble and runs the registered pre-exit flush callback, if any.
pub fn flush_before_exit() {
    #[cfg(unix)]
    crate::input::pad::stop_active_hid_rumble();
    let ptr = EXIT_FLUSH.load(Ordering::Acquire);
    if ptr != 0 {
        // SAFETY: `ptr` was stored from a valid `fn()` by [`register_exit_flush`].
        let f: fn() = unsafe { std::mem::transmute(ptr) };
        f();
    }
}

/// Ends the process now with `code`: flushes any registered log writer and writes profile data
/// (in `-Cprofile-generate` builds), then exits immediately without running destructors.
pub fn exit_now(code: i32) -> ! {
    flush_before_exit();
    write_profile();
    #[cfg(unix)]
    {
        // SAFETY: `_exit` takes an integer and does not return.
        unsafe { libc::_exit(code) }
    }
    #[cfg(windows)]
    {
        // SAFETY: `ExitProcess` terminates the process immediately.
        unsafe { windows_sys::Win32::System::Threading::ExitProcess(code as u32) }
    }
}

/// Flushes any registered log writer, then terminates the process with `abort`.
pub fn abort_now() -> ! {
    flush_before_exit();
    std::process::abort()
}

#[cfg(unix)]
fn interface_request(name: &str) -> io::Result<libc::ifreq> {
    if name.len() >= libc::IFNAMSIZ || name.bytes().any(|b| b == 0) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    // SAFETY: `ifreq` is plain C data, valid all zero.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    for (to, &from) in request.ifr_name.iter_mut().zip(name.as_bytes()) {
        *to = from as libc::c_char;
    }
    Ok(request)
}

#[cfg(unix)]
pub fn interface_flags(socket: BorrowedFd<'_>, name: &str) -> io::Result<i32> {
    let mut request = interface_request(name)?;
    // SAFETY: `SIOCGIFFLAGS` writes the flags into our local `ifreq`.
    if unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFFLAGS as _, &mut request) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `ifru_flags` is the member `SIOCGIFFLAGS` fills; every bit pattern is a `c_short`.
    Ok(i32::from(unsafe { request.ifr_ifru.ifru_flags }))
}

#[cfg(unix)]
pub fn set_interface_flags(socket: BorrowedFd<'_>, name: &str, flags: i32) -> io::Result<()> {
    let mut request = interface_request(name)?;
    request.ifr_ifru.ifru_flags = flags as libc::c_short;
    // SAFETY: `SIOCSIFFLAGS` reads our local `ifreq`.
    if unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFFLAGS as _, &request) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_marker() {
        // SAFETY: async-signal-safe `write(2)` to stderr for exit-hook verification.
        unsafe {
            libc::write(2, c"EXIT_FLUSH_RAN\n".as_ptr().cast(), 15);
        }
    }

    #[test]
    fn registered_exit_flush_runs_on_process_exit_and_exit_now() {
        for mode in ["child-process-exit", "child-exit-now"] {
            if std::env::args().any(|a| a == mode) {
                register_exit_flush(write_marker);
                if mode == "child-process-exit" {
                    std::process::exit(0);
                } else {
                    exit_now(0);
                }
            }
        }
        let exe = std::env::current_exe().unwrap();
        for mode in ["child-process-exit", "child-exit-now"] {
            let out = std::process::Command::new(&exe)
                .args([
                    "--exact",
                    "sys::tests::registered_exit_flush_runs_on_process_exit_and_exit_now",
                    "--test-threads=1",
                    mode,
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "{mode}: status {:?}", out.status);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.contains("EXIT_FLUSH_RAN"),
                "{mode}: exit flush marker missing from stderr: {stderr:?}"
            );
        }
    }
}
