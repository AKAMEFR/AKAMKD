use std::sync::atomic::AtomicU32;

use crate::clock::{self, Deadline};

#[cfg(unix)]
use std::ptr;

#[cfg(unix)]
const FUTEX_WAIT_BITSET_PRIVATE: libc::c_int = libc::FUTEX_WAIT_BITSET | libc::FUTEX_PRIVATE_FLAG;
#[cfg(unix)]
const FUTEX_WAKE_PRIVATE: libc::c_int = libc::FUTEX_WAKE | libc::FUTEX_PRIVATE_FLAG;
#[cfg(unix)]
const FUTEX_WAKE_BITSET_PRIVATE: libc::c_int = libc::FUTEX_WAKE_BITSET | libc::FUTEX_PRIVATE_FLAG;
#[cfg(unix)]
const FUTEX_BITSET_MATCH_ANY: u32 = u32::MAX;

#[cfg(unix)]
const SYS_FUTEX_WAITV: libc::c_long = 449;
#[cfg(unix)]
const FUTEX_32: u32 = 2;
#[cfg(unix)]
const FUTEX_WAITV_FLAGS: u32 = FUTEX_32 | libc::FUTEX_PRIVATE_FLAG as u32;

pub(crate) const MAX_WORDS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Woke {
    /// A wake came.
    Woken,
    /// The word no longer held what was expected.
    Again,
    TimedOut,
    /// A signal ended the wait.
    Interrupted,
}

#[cfg(unix)]
#[repr(C)]
#[derive(Clone, Copy)]
struct Waitv {
    val: u64,
    uaddr: u64,
    flags: u32,
    reserved: u32,
}

#[cfg(unix)]
const NO_WAITER: Waitv = Waitv {
    val: 0,
    uaddr: 0,
    flags: 0,
    reserved: 0,
};

#[cfg(unix)]
fn errno() -> libc::c_int {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

#[cfg(unix)]
fn result(rc: libc::c_long) -> Woke {
    if rc >= 0 {
        return Woke::Woken;
    }
    match errno() {
        libc::ETIMEDOUT => Woke::TimedOut,
        libc::EINTR => Woke::Interrupted,
        _ => Woke::Again,
    }
}

#[cfg(windows)]
fn deadline_ms(deadline: Deadline) -> Option<u32> {
    use windows_sys::Win32::System::Threading::INFINITE;
    match deadline {
        Deadline::Never => Some(INFINITE),
        Deadline::Monotonic(at) => {
            let now = clock::monotonic();
            let rem = at.checked_sub(now)?;
            let ms = rem.as_millis().min(u32::MAX as u128 - 1) as u32;
            Some(ms.max(if rem.is_zero() { 0 } else { 1 }))
        }
        Deadline::Realtime(at) => {
            let now = clock::wall();
            let rem = at.checked_sub(now)?;
            let ms = rem.as_millis().min(u32::MAX as u128 - 1) as u32;
            Some(ms.max(if rem.is_zero() { 0 } else { 1 }))
        }
    }
}

/// Sleeps while `word` holds `expected`, until a [`wake`] or `deadline`.
pub fn wait(word: &AtomicU32, expected: u32, deadline: Deadline) -> Woke {
    #[cfg(unix)]
    {
        wait_bitset(word, expected, deadline, FUTEX_BITSET_MATCH_ANY)
    }
    #[cfg(windows)]
    {
        wait_bitset(word, expected, deadline, u32::MAX)
    }
}

pub(crate) fn wait_bitset(word: &AtomicU32, expected: u32, deadline: Deadline, mask: u32) -> Woke {
    #[cfg(unix)]
    {
        let (on, at) = match deadline {
            Deadline::Never => (0, None),
            Deadline::Monotonic(at) => (0, Some(clock::timespec(at))),
            Deadline::Realtime(at) => (libc::FUTEX_CLOCK_REALTIME, Some(clock::timespec(at))),
        };
        let timeout = at
            .as_ref()
            .map_or(ptr::null(), |d| d as *const libc::timespec);
        // SAFETY: `word` is a live aligned u32; `timeout` is null or a valid absolute timespec on the
        // clock `on` names.
        result(unsafe {
            libc::syscall(
                libc::SYS_futex,
                word.as_ptr(),
                FUTEX_WAIT_BITSET_PRIVATE | on,
                expected,
                timeout,
                ptr::null::<u32>(),
                mask,
            )
        })
    }
    #[cfg(windows)]
    {
        use std::sync::atomic::Ordering;
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_TIMEOUT};
        use windows_sys::Win32::System::Threading::WaitOnAddress;

        let _ = mask;
        if word.load(Ordering::Acquire) != expected {
            return Woke::Again;
        }
        let Some(timeout_ms) = deadline_ms(deadline) else {
            return Woke::TimedOut;
        };
        let compare = expected;
        // SAFETY: `word` and `compare` are valid aligned 4-byte addresses for the duration of the wait.
        let ok = unsafe {
            WaitOnAddress(
                word.as_ptr() as *const core::ffi::c_void,
                (&compare as *const u32) as *const core::ffi::c_void,
                core::mem::size_of::<u32>(),
                timeout_ms,
            )
        };
        if ok != 0 {
            Woke::Woken
        } else if unsafe { GetLastError() } == ERROR_TIMEOUT {
            Woke::TimedOut
        } else {
            Woke::Again
        }
    }
}

#[cfg(unix)]
pub(crate) fn wait_any<'a>(
    count: usize,
    word: impl Fn(usize) -> (&'a AtomicU32, u32),
    deadline: Option<&libc::timespec>,
) -> Woke {
    let count = count.min(MAX_WORDS);
    let mut waiters = [NO_WAITER; MAX_WORDS];
    for (i, slot) in waiters[..count].iter_mut().enumerate() {
        let (at, seen) = word(i);
        *slot = Waitv {
            val: u64::from(seen),
            uaddr: at.as_ptr() as u64,
            flags: FUTEX_WAITV_FLAGS,
            reserved: 0,
        };
    }
    let timeout = deadline.map_or(ptr::null(), |d| d as *const libc::timespec);
    // SAFETY: every `uaddr` is a live aligned u32 borrowed for the call; `timeout` is null or a
    // valid absolute timespec on `CLOCK_MONOTONIC`.
    result(unsafe {
        libc::syscall(
            SYS_FUTEX_WAITV,
            waiters.as_ptr(),
            count as u32,
            0u32,
            timeout,
            libc::CLOCK_MONOTONIC,
        )
    })
}

#[cfg(windows)]
pub(crate) fn wait_any<'a>(
    count: usize,
    word: impl Fn(usize) -> (&'a AtomicU32, u32),
    deadline: Deadline,
) -> Woke {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::System::Threading::WaitOnAddress;

    let count = count.min(MAX_WORDS);
    if count == 0 {
        return Woke::Again;
    }
    loop {
        for i in 0..count {
            let (at, seen) = word(i);
            if at.load(Ordering::Acquire) != seen {
                return Woke::Again;
            }
        }
        let Some(rem_ms) = deadline_ms(deadline) else {
            return Woke::TimedOut;
        };
        if rem_ms == 0 {
            return Woke::TimedOut;
        }
        let (first, expected) = word(0);
        let slice_ms = rem_ms.min(1);
        let compare = expected;
        // SAFETY: `first` and `compare` are valid aligned 4-byte addresses for the duration of the wait.
        let ok = unsafe {
            WaitOnAddress(
                first.as_ptr() as *const core::ffi::c_void,
                (&compare as *const u32) as *const core::ffi::c_void,
                core::mem::size_of::<u32>(),
                slice_ms,
            )
        };
        if ok != 0 {
            return Woke::Woken;
        }
    }
}

/// Wakes at most `n` waiters on `word`; how many it woke.
pub fn wake(word: &AtomicU32, n: u32) -> u32 {
    wake_at(word.as_ptr(), n)
}

pub(crate) fn wake_at(at: *const u32, n: u32) -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: the kernel checks the futex address. No user-space dereference is needed.
        let woke = unsafe {
            libc::syscall(
                libc::SYS_futex,
                at,
                FUTEX_WAKE_PRIVATE,
                n.min(i32::MAX as u32) as i32,
                ptr::null::<libc::timespec>(),
                ptr::null::<u32>(),
                0u32,
            )
        };
        u32::try_from(woke).unwrap_or(0)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{WakeByAddressAll, WakeByAddressSingle};
        if n == 0 {
            return 0;
        }
        // SAFETY: Windows WaitOnAddress keys by address without dereferencing user memory.
        unsafe {
            if n == 1 {
                WakeByAddressSingle(at as *const core::ffi::c_void);
            } else {
                WakeByAddressAll(at as *const core::ffi::c_void);
            }
        }
        n
    }
}

pub(crate) fn wake_bitset_at(at: *const u32, n: u32, mask: u32) -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: the kernel checks the futex address. No user-space dereference is needed.
        let woke = unsafe {
            libc::syscall(
                libc::SYS_futex,
                at,
                FUTEX_WAKE_BITSET_PRIVATE,
                n.min(i32::MAX as u32) as i32,
                ptr::null::<libc::timespec>(),
                ptr::null::<u32>(),
                mask,
            )
        };
        u32::try_from(woke).unwrap_or(0)
    }
    #[cfg(windows)]
    {
        let _ = mask;
        wake_at(at, n)
    }
}

/// Whether this kernel has `futex_waitv` (Linux 5.16), asked with no words: a kernel that has it
/// refuses that as invalid, one that does not as unknown.
pub(crate) fn has_waitv() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: no words and no timeout: nothing is read or written.
        let rc = unsafe {
            libc::syscall(
                SYS_FUTEX_WAITV,
                ptr::null::<Waitv>(),
                0u32,
                0u32,
                ptr::null::<libc::timespec>(),
                libc::CLOCK_MONOTONIC,
            )
        };
        !(rc < 0 && errno() == libc::ENOSYS)
    }
    #[cfg(windows)]
    {
        false
    }
}
