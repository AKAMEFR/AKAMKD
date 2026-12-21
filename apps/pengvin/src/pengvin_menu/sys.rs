#![allow(unsafe_code, non_snake_case)]

use std::ffi::c_void;
use std::path::PathBuf;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "VirtualAlloc"]
    fn win32_virtual_alloc(addr: *mut c_void, size: usize, alloc_type: u32, protect: u32) -> *mut c_void;
    #[link_name = "VirtualProtect"]
    fn win32_virtual_protect(addr: *mut c_void, size: usize, new_protect: u32, old_protect: *mut u32) -> i32;
    #[link_name = "FlushInstructionCache"]
    fn win32_flush_icache(proc: *mut c_void, base: *const c_void, size: usize) -> i32;
    #[link_name = "GetCurrentProcess"]
    fn win32_get_current_process() -> *mut c_void;
}

pub unsafe fn VirtualAlloc(addr: *mut c_void, size: usize, ty: u32, protect: u32) -> *mut c_void {
    #[cfg(windows)]
    {
        let alloc_type = if ty == 0 { 0x3000 } else { ty };
        unsafe { win32_virtual_alloc(addr, size, alloc_type, protect) }
    }
    #[cfg(unix)]
    {
        let _ = ty;
        use pengvin_linux::mem::{Access, Owner, Place};
        let access = match protect {
            0x40 => Access::ReadWriteExecute,
            0x20 => Access::ReadExecute,
            0x04 => Access::ReadWrite,
            0x02 => Access::Read,
            _ => Access::ReadWriteExecute,
        };
        let page = 0x1000usize;
        let commit_len = (size + page - 1) & !(page - 1);
        let gran = 0x10000usize;
        let reserve_len = (commit_len + gran - 1) & !(gran - 1);
        let place = if addr.is_null() {
            Place::Anywhere
        } else {
            Place::At((addr as usize) & !(gran - 1))
        };
        if let Ok(base) = pengvin_linux::mem::reserve(place, reserve_len, gran, Owner::Ours) {
            if pengvin_linux::mem::commit(base, commit_len, access).is_ok() {
                return base as *mut c_void;
            }
            let _ = pengvin_linux::mem::release(base);
        }
        let prot = access.bits();
        let mut flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS;
        if !addr.is_null() {
            flags |= libc::MAP_FIXED_NOREPLACE;
        }
        let p = unsafe { libc::mmap(addr, commit_len, prot, flags, -1, 0) };
        if p == libc::MAP_FAILED {
            std::ptr::null_mut()
        } else {
            p
        }
    }
}

pub unsafe fn VirtualProtect(addr: *mut c_void, size: usize, new: u32, old: *mut u32) -> i32 {
    #[cfg(windows)]
    {
        let mut dummy = 0u32;
        let out = if old.is_null() { &mut dummy } else { old };
        unsafe { win32_virtual_protect(addr, size, new, out) }
    }
    #[cfg(unix)]
    {
        let page = 0x1000usize;
        let start = (addr as usize) & !(page - 1);
        let end = ((addr as usize) + size + page - 1) & !(page - 1);
        let prot = match new {
            0x40 => libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
            0x20 => libc::PROT_READ | libc::PROT_EXEC,
            0x04 => libc::PROT_READ | libc::PROT_WRITE,
            0x02 => libc::PROT_READ,
            _ => libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
        };
        if !old.is_null() {
            unsafe { *old = if new == 0x40 { 0x20 } else { 0x04 } };
        }
        let rc = unsafe { libc::mprotect(start as *mut c_void, end - start, prot) };
        if rc == 0 { 1 } else { 0 }
    }
}

pub unsafe fn FlushInstructionCache(proc: *mut c_void, base: *const c_void, size: usize) -> i32 {
    #[cfg(windows)]
    {
        unsafe { win32_flush_icache(proc, base, size) }
    }
    #[cfg(unix)]
    {
        let _ = (proc, base, size);
        1
    }
}

pub unsafe fn GetCurrentProcess() -> *mut c_void {
    #[cfg(windows)]
    {
        unsafe { win32_get_current_process() }
    }
    #[cfg(unix)]
    {
        std::ptr::null_mut()
    }
}

pub fn peek(addr: usize, n: usize) -> Option<Vec<u8>> {
    if n == 0 || addr < 0x10000 || addr.checked_add(n)? > 1 << 47 {
        return None;
    }
    let mut bytes = vec![0; n];
    pengvin_loader::title_read::read(addr as u64, &mut bytes).then_some(bytes)
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default()
}
