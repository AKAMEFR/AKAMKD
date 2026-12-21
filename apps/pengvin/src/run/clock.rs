#[cfg(unix)]
use std::ffi::CStr;

#[cfg(unix)]
pub fn now() -> libc::time_t {
    unsafe { libc::time(std::ptr::null_mut()) }
}

#[cfg(windows)]
pub fn now() -> libc::time_t {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0)
}

#[cfg(unix)]
fn format(at: libc::time_t, pattern: &CStr) -> String {
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    let mut text = [0u8; 64];
    let written = unsafe {
        libc::localtime_r(&at, &mut local);
        libc::strftime(text.as_mut_ptr().cast(), text.len(), pattern.as_ptr(), &local)
    };
    String::from_utf8_lossy(&text[..written]).into_owned()
}

#[cfg(windows)]
mod win_time {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct SystemTime {
        pub year: u16,
        pub month: u16,
        pub day_of_week: u16,
        pub day: u16,
        pub hour: u16,
        pub minute: u16,
        pub second: u16,
        pub milliseconds: u16,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToLocalFileTime(utc: *const FileTime, local: *mut FileTime) -> i32;
        fn FileTimeToSystemTime(ft: *const FileTime, st: *mut SystemTime) -> i32;
    }

    const EPOCH_DIFF_SECS: i64 = 11_644_473_600;
    const TICKS_PER_SEC: i64 = 10_000_000;

    /// Returns local `(SystemTime, utc_offset_minutes)`.
    pub fn local_parts(at: libc::time_t) -> (SystemTime, i32) {
        let ticks = (at as i64).saturating_add(EPOCH_DIFF_SECS).saturating_mul(TICKS_PER_SEC);
        let ticks_u = ticks.max(0) as u64;
        let utc = FileTime {
            low: ticks_u as u32,
            high: (ticks_u >> 32) as u32,
        };
        let mut local = FileTime::default();
        let mut st = SystemTime::default();
        unsafe {
            if FileTimeToLocalFileTime(&utc, &mut local) != 0 {
                let _ = FileTimeToSystemTime(&local, &mut st);
                let local_u = (local.low as u64) | ((local.high as u64) << 32);
                let diff_secs = (local_u as i128 - ticks_u as i128) / (TICKS_PER_SEC as i128);
                return (st, (diff_secs / 60) as i32);
            }
            let _ = FileTimeToSystemTime(&utc, &mut st);
        }
        (st, 0)
    }

    pub fn month_abbr(month: u16) -> &'static str {
        match month {
            1 => "Jan",
            2 => "Feb",
            3 => "Mar",
            4 => "Apr",
            5 => "May",
            6 => "Jun",
            7 => "Jul",
            8 => "Aug",
            9 => "Sep",
            10 => "Oct",
            11 => "Nov",
            12 => "Dec",
            _ => "Jan",
        }
    }
}

#[cfg(unix)]
pub fn compact(at: libc::time_t) -> String {
    format(at, c"%Y%m%d-%H%M%S")
}

#[cfg(windows)]
pub fn compact(at: libc::time_t) -> String {
    let (st, _) = win_time::local_parts(at);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        st.year, st.month, st.day, st.hour, st.minute, st.second
    )
}

#[cfg(unix)]
pub fn iso(at: libc::time_t) -> String {
    format(at, c"%Y-%m-%dT%H:%M:%S%z")
}

#[cfg(windows)]
pub fn iso(at: libc::time_t) -> String {
    let (st, offset_min) = win_time::local_parts(at);
    let sign = if offset_min < 0 { '-' } else { '+' };
    let abs = offset_min.unsigned_abs();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}{:02}{:02}",
        st.year, st.month, st.day, st.hour, st.minute, st.second, sign, abs / 60, abs % 60
    )
}

/// "Dec 14" this year, "Dec 14, 2025" before it.
#[cfg(unix)]
pub fn date(at: libc::time_t) -> String {
    if format(at, c"%Y") == format(now(), c"%Y") { format(at, c"%b %-d") } else { format(at, c"%b %-d, %Y") }
}

/// "Dec 14" this year, "Dec 14, 2025" before it.
#[cfg(windows)]
pub fn date(at: libc::time_t) -> String {
    let (st, _) = win_time::local_parts(at);
    let (cur, _) = win_time::local_parts(now());
    let mon = win_time::month_abbr(st.month);
    if st.year == cur.year {
        format!("{mon} {}", st.day)
    } else {
        format!("{mon} {}, {:04}", st.day, st.year)
    }
}

#[cfg(unix)]
pub fn journal(at: libc::time_t) -> String {
    format(at, c"%Y-%m-%d %H:%M:%S")
}

#[cfg(windows)]
pub fn journal(at: libc::time_t) -> String {
    let (st, _) = win_time::local_parts(at);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.year, st.month, st.day, st.hour, st.minute, st.second
    )
}
