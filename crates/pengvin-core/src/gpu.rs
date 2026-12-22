pub mod phase;
pub mod shadows;
pub mod streamed;

use std::path::{Path, PathBuf};

pub const AMD: u32 = 0x1002;
pub const NVIDIA: u32 = 0x10de;
pub const INTEL: u32 = 0x8086;

pub fn pci_table() -> Option<String> {
    ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"]
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
}

#[derive(Debug, Clone)]
pub struct Gpu {
    pub sysfs: PathBuf,
    pub vendor: u32,
    pub device: String,
    pub revision: String,
    pub boot: bool,
    pub memory: u64,
}

fn read(path: PathBuf) -> Option<String> {
    Some(std::fs::read_to_string(path).ok()?.trim().to_owned())
}

fn hex(text: &str) -> Option<u64> {
    u64::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
}

fn vram(dir: &Path) -> Option<u64> {
    read(dir.join("mem_info_vram_total"))?.parse().ok()
}

#[cfg(not(target_os = "windows"))]
fn memory(dir: &Path) -> u64 {
    vram(dir).max(memory_bar(dir)).unwrap_or(0)
}

fn memory_bar(dir: &Path) -> Option<u64> {
    read(dir.join("resource"))?
        .lines()
        .take(6)
        .filter_map(|line| {
            let mut words = line.split_whitespace().map(hex);
            let (start, end, flags) = (words.next()??, words.next()??, words.next()??);
            (flags & 0x200 != 0 && end > start).then(|| end - start + 1)
        })
        .max()
}

pub fn pci_window(dir: &Path) -> Option<u64> {
    let bar = memory_bar(dir)?;
    let visible = read(dir.join("mem_info_vis_vram_total")).and_then(|text| text.parse::<u64>().ok());
    if visible.is_some_and(|bytes| bytes > bar && Some(bytes) == vram(dir)) {
        return None;
    }
    Some(bar)
}

#[cfg(target_os = "windows")]
fn windows_nvml_gpus() -> Vec<Gpu> {
    use std::ffi::c_void;
    #[repr(C)]
    struct NvmlPciInfo {
        bus_id_legacy: [u8; 16],
        domain: u32,
        bus: u32,
        device: u32,
        pci_device_id: u32,
        pci_subsystem_id: u32,
        bus_id: [u8; 32],
    }
    #[repr(C)]
    struct NvmlMemory {
        total: u64,
        free: u64,
        used: u64,
    }
    unsafe extern "system" {
        fn LoadLibraryA(lpLibFileName: *const i8) -> *mut c_void;
        fn GetProcAddress(hModule: *mut c_void, lpProcName: *const i8) -> *const c_void;
        fn FreeLibrary(hLibModule: *mut c_void) -> i32;
    }
    let lib = unsafe { LoadLibraryA(c"nvml.dll".as_ptr()) };
    if lib.is_null() {
        return Vec::new();
    }
    let sym = |name: &std::ffi::CStr| unsafe { GetProcAddress(lib, name.as_ptr()) };
    let (init_p, shut_p, count_p, handle_p, pci_p, mem_p) = (
        sym(c"nvmlInit_v2"),
        sym(c"nvmlShutdown"),
        sym(c"nvmlDeviceGetCount_v2"),
        sym(c"nvmlDeviceGetHandleByIndex_v2"),
        sym(c"nvmlDeviceGetPciInfo_v3"),
        sym(c"nvmlDeviceGetMemoryInfo"),
    );
    if init_p.is_null() || shut_p.is_null() || count_p.is_null() || handle_p.is_null() || pci_p.is_null() || mem_p.is_null() {
        unsafe { FreeLibrary(lib) };
        return Vec::new();
    }
    let init: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(init_p) };
    let shut: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(shut_p) };
    let get_count: unsafe extern "C" fn(*mut u32) -> i32 = unsafe { std::mem::transmute(count_p) };
    let get_handle: unsafe extern "C" fn(u32, *mut *mut c_void) -> i32 = unsafe { std::mem::transmute(handle_p) };
    let get_pci: unsafe extern "C" fn(*mut c_void, *mut NvmlPciInfo) -> i32 = unsafe { std::mem::transmute(pci_p) };
    let get_mem: unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32 = unsafe { std::mem::transmute(mem_p) };

    let mut found = Vec::new();
    if unsafe { init() } == 0 {
        let mut count = 0u32;
        if unsafe { get_count(&mut count) } == 0 {
            for i in 0..count {
                let mut dev = std::ptr::null_mut();
                if unsafe { get_handle(i, &mut dev) } != 0 || dev.is_null() {
                    continue;
                }
                let mut pci: NvmlPciInfo = unsafe { std::mem::zeroed() };
                let mut mem: NvmlMemory = unsafe { std::mem::zeroed() };
                if unsafe { get_pci(dev, &mut pci) } != 0 {
                    continue;
                }
                let total_vram = if unsafe { get_mem(dev, &mut mem) } == 0 { mem.total } else { 0 };
                let vendor = pci.pci_device_id & 0xffff;
                let device_id = (pci.pci_device_id >> 16) & 0xffff;
                let bus_end = pci.bus_id.iter().position(|&b| b == 0).unwrap_or(pci.bus_id.len());
                let bus = String::from_utf8_lossy(&pci.bus_id[..bus_end]).into_owned();
                found.push(Gpu {
                    sysfs: PathBuf::from(bus),
                    vendor,
                    device: format!("0x{device_id:04x}"),
                    revision: String::new(),
                    boot: i == 0,
                    memory: total_vram,
                });
            }
        }
        unsafe { shut() };
    }
    unsafe { FreeLibrary(lib) };
    found
}

pub fn gpus() -> Vec<Gpu> {
    #[cfg(target_os = "windows")]
    {
        return windows_nvml_gpus();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let Ok(devices) = std::fs::read_dir("/sys/bus/pci/devices") else {
            return Vec::new();
        };
        let mut found: Vec<Gpu> = devices
            .flatten()
            .filter_map(|entry| {
                let dir = entry.path();
                if !read(dir.join("class"))?.starts_with("0x03") {
                    return None;
                }
                Some(Gpu {
                    vendor: u32::try_from(hex(&read(dir.join("vendor"))?)?).ok()?,
                    device: read(dir.join("device")).unwrap_or_default(),
                    revision: read(dir.join("revision")).unwrap_or_default(),
                    boot: read(dir.join("boot_vga")).is_some_and(|flag| flag == "1"),
                    memory: memory(&dir),
                    sysfs: dir,
                })
            })
            .collect();
        found.sort_by(|a, b| a.sysfs.cmp(&b.sysfs));
        found
    }
}

impl Gpu {
    pub fn device_id(&self) -> Option<u32> {
        hex(&self.device).and_then(|id| u32::try_from(id).ok())
    }
}

/// The PCIe links between a card and the processor, from the root port down, as (the end facing the processor,
/// its lanes now, the most it can use). Below the root port, ports alternate: the root port and a switch's
/// downstream ports face the card, the card and a switch's upstream port face the processor. Each end of a link
/// shows that link, so only the ends that face the processor are read: the device's own lanes, not a wider slot's.
/// The last is the card's own, which behind a switch on the card can be one inside it. Empty for graphics inside
/// the processor. `device` is the card's path under /sys/devices.
pub fn pcie_ends(device: &Path) -> Vec<(PathBuf, u32, u32)> {
    let function = |dir: &&Path| {
        dir.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
            let bytes = name.as_bytes();
            bytes.len() == 12 && bytes[4] == b':' && bytes[7] == b':' && bytes[10] == b'.'
        })
    };
    let number = |path: PathBuf| read(path)?.parse::<u32>().ok();
    if number(device.join("current_link_width")).is_none() {
        return Vec::new();
    }
    let path: Vec<&Path> = device.ancestors().take_while(function).collect();
    path.iter()
        .rev()
        .skip(1)
        .step_by(2)
        .filter_map(|dir| {
            let lanes = number(dir.join("current_link_width")).filter(|&lanes| lanes > 0)?;
            Some((dir.to_path_buf(), lanes, number(dir.join("max_link_width")).unwrap_or(lanes)))
        })
        .collect()
}
