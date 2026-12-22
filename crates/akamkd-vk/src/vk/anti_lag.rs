//! Low-latency pacing: NVIDIA Reflex (`VK_NV_low_latency2`) on NVIDIA GPUs and AMD Anti-Lag 2 (`VK_AMD_anti_lag`)
//! on AMD GPUs, chosen by `display.frame_start = "anti_lag"`. Extensions are enabled whenever the card offers them,
//! so the menu can switch low-latency pacing on and off while the title runs.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::context::VkContext;
use super::ffi::{
    VK_ANTI_LAG_MODE_OFF_AMD, VK_ANTI_LAG_MODE_ON_AMD, VK_ANTI_LAG_STAGE_INPUT_AMD,
    VK_ANTI_LAG_STAGE_PRESENT_AMD, VK_FALSE, VK_LATENCY_MARKER_INPUT_SAMPLE_NV,
    VK_LATENCY_MARKER_PRESENT_END_NV, VK_LATENCY_MARKER_PRESENT_START_NV,
    VK_LATENCY_MARKER_SIMULATION_START_NV, VK_NULL_HANDLE, VK_STRUCTURE_TYPE_ANTI_LAG_DATA_AMD,
    VK_STRUCTURE_TYPE_ANTI_LAG_PRESENTATION_INFO_AMD, VK_STRUCTURE_TYPE_LATENCY_SLEEP_INFO_NV,
    VK_STRUCTURE_TYPE_LATENCY_SLEEP_MODE_INFO_NV, VK_STRUCTURE_TYPE_SET_LATENCY_MARKER_INFO_NV,
    VK_SUCCESS, VK_TRUE, VkAntiLagDataAMD, VkAntiLagPresentationInfoAMD, VkLatencySleepInfoNV,
    VkLatencySleepModeInfoNV, VkSemaphore, VkSetLatencyMarkerInfoNV, VkSwapchainKHR,
};
use crate::settings::FrameStart;

const REFLEX_WAIT_TIMEOUT_NS: u64 = 100_000_000;

/// Whether the card offers native low-latency pacing (NVIDIA Reflex or AMD Anti-Lag 2).
pub fn offered() -> bool {
    device_reflex().is_some() || device().is_some()
}

fn device() -> Option<&'static VkContext> {
    let ctx = crate::console_side::context()?;
    (ctx.extensions.anti_lag && ctx.dev.anti_lag_update_amd.is_some()).then_some(ctx)
}

fn device_reflex() -> Option<&'static VkContext> {
    let ctx = crate::console_side::context()?;
    (ctx.extensions.low_latency2
        && ctx.dev.set_latency_sleep_mode_nv.is_some()
        && ctx.dev.latency_sleep_nv.is_some()
        && ctx.dev.set_latency_marker_nv.is_some())
    .then_some(ctx)
}

/// Active swapchain handle for `VK_NV_low_latency2` (Reflex) calls.
static REFLEX_SWAPCHAIN: AtomicU64 = AtomicU64::new(VK_NULL_HANDLE);
/// Whether NVIDIA Reflex sleep mode is currently turned on.
static REFLEX_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Last `minimumIntervalUs` configured on the active swapchain (`u32::MAX` = unset).
static REFLEX_LAST_INTERVAL_US: AtomicU32 = AtomicU32::new(u32::MAX);
/// Last `presentID` submitted to Reflex markers.
static REFLEX_PRESENT_ID: AtomicU64 = AtomicU64::new(0);

struct ReflexSleep {
    ctx: &'static VkContext,
    semaphore: VkSemaphore,
    counter: AtomicU64,
}

static REFLEX_SLEEP: OnceLock<Option<ReflexSleep>> = OnceLock::new();

fn reflex_sleep(ctx: &'static VkContext) -> Option<&'static ReflexSleep> {
    REFLEX_SLEEP
        .get_or_init(|| {
            Some(ReflexSleep {
                ctx,
                semaphore: ctx.create_timeline_semaphore(0).ok()?,
                counter: AtomicU64::new(0),
            })
        })
        .as_ref()
        .filter(|s| std::ptr::eq(s.ctx, ctx))
}

/// Register the newly created swapchain for NVIDIA Reflex (`VK_NV_low_latency2`).
pub(crate) fn register_swapchain(swapchain: VkSwapchainKHR) {
    REFLEX_SWAPCHAIN.store(swapchain, Ordering::Release);
    REFLEX_ACTIVE.store(false, Ordering::Release);
    REFLEX_LAST_INTERVAL_US.store(u32::MAX, Ordering::Release);
}

/// Clear the registered swapchain before it is destroyed.
pub(crate) fn unregister_swapchain(swapchain: VkSwapchainKHR) {
    if REFLEX_SWAPCHAIN
        .compare_exchange(swapchain, VK_NULL_HANDLE, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        REFLEX_ACTIVE.store(false, Ordering::Release);
        REFLEX_LAST_INTERVAL_US.store(u32::MAX, Ordering::Release);
    }
}

fn active_reflex_swapchain() -> Option<VkSwapchainKHR> {
    let sc = REFLEX_SWAPCHAIN.load(Ordering::Acquire);
    (sc != VK_NULL_HANDLE).then_some(sc)
}

fn turn_off_reflex(ctx: &VkContext, reason: &'static str) {
    if !REFLEX_ACTIVE.swap(false, Ordering::AcqRel) {
        return;
    }
    REFLEX_LAST_INTERVAL_US.store(u32::MAX, Ordering::Release);
    let (Some(set_mode), Some(swapchain)) = (ctx.dev.set_latency_sleep_mode_nv, active_reflex_swapchain()) else {
        return;
    };
    let info = VkLatencySleepModeInfoNV {
        sType: VK_STRUCTURE_TYPE_LATENCY_SLEEP_MODE_INFO_NV,
        pNext: std::ptr::null(),
        lowLatencyMode: VK_FALSE,
        lowLatencyBoost: VK_FALSE,
        minimumIntervalUs: 0,
    };
    // SAFETY: `ctx.device` and `swapchain` are live while registered; `info` outlives the call.
    unsafe { set_mode(ctx.device, swapchain, &info) };
    tracing::info!("{reason}");
}

fn reflex_marker(ctx: &VkContext, swapchain: VkSwapchainKHR, present_id: u64, marker: u32) {
    let Some(set_marker) = ctx.dev.set_latency_marker_nv else {
        return;
    };
    let info = VkSetLatencyMarkerInfoNV {
        sType: VK_STRUCTURE_TYPE_SET_LATENCY_MARKER_INFO_NV,
        pNext: std::ptr::null(),
        presentID: present_id,
        marker,
    };
    // SAFETY: `ctx.device` and `swapchain` are live; `info` outlives the call.
    unsafe { set_marker(ctx.device, swapchain, &info) };
}

fn update_reflex_input(ctx: &'static VkContext, frame: u64) -> bool {
    let (Some(set_mode), Some(sleep_fn), Some(swapchain), Some(sync)) = (
        ctx.dev.set_latency_sleep_mode_nv,
        ctx.dev.latency_sleep_nv,
        active_reflex_swapchain(),
        reflex_sleep(ctx),
    ) else {
        return false;
    };

    let min_us = min_interval_us(crate::pacing::policy().interval());
    let was_active = REFLEX_ACTIVE.load(Ordering::Acquire);
    let prev_us = REFLEX_LAST_INTERVAL_US.load(Ordering::Acquire);
    if !was_active || prev_us != min_us {
        let mode_info = VkLatencySleepModeInfoNV {
            sType: VK_STRUCTURE_TYPE_LATENCY_SLEEP_MODE_INFO_NV,
            pNext: std::ptr::null(),
            lowLatencyMode: VK_TRUE,
            lowLatencyBoost: VK_TRUE,
            minimumIntervalUs: min_us,
        };
        // SAFETY: `ctx.device` and `swapchain` are live; `mode_info` outlives the call.
        let res = unsafe { set_mode(ctx.device, swapchain, &mode_info) };
        if res != VK_SUCCESS {
            return false;
        }
        REFLEX_LAST_INTERVAL_US.store(min_us, Ordering::Release);
        if !REFLEX_ACTIVE.swap(true, Ordering::AcqRel) {
            tracing::info!(minimum_interval_us = min_us, "NVIDIA Reflex (VK_NV_low_latency2) on + Boost");
        }
    }

    let next_val = sync.counter.fetch_add(1, Ordering::AcqRel) + 1;
    let sleep_info = VkLatencySleepInfoNV {
        sType: VK_STRUCTURE_TYPE_LATENCY_SLEEP_INFO_NV,
        pNext: std::ptr::null(),
        signalSemaphore: sync.semaphore,
        value: next_val,
    };
    // SAFETY: `ctx.device`, `swapchain`, and timeline `sync.semaphore` are live; `sleep_info` outlives the call.
    if unsafe { sleep_fn(ctx.device, swapchain, &sleep_info) } == VK_SUCCESS {
        let _ = ctx.wait_timeline(sync.semaphore, next_val, REFLEX_WAIT_TIMEOUT_NS);
    }

    let present_id = frame.max(1);
    REFLEX_PRESENT_ID.store(present_id, Ordering::Release);
    reflex_marker(ctx, swapchain, present_id, VK_LATENCY_MARKER_SIMULATION_START_NV);
    reflex_marker(ctx, swapchain, present_id, VK_LATENCY_MARKER_INPUT_SAMPLE_NV);
    true
}

/// Whether the title-frame GPU pacer is currently active (fast atomic check for submit paths).
#[inline]
pub fn pacer_active() -> bool {
    super::frame_pacer::is_active()
}

/// Whether RADV's native pacer was last turned on by an update of ours.
static RADV_PACING: AtomicBool = AtomicBool::new(false);

fn turn_off_radv(ctx: &VkContext, reason: &'static str) {
    if !RADV_PACING.swap(false, Ordering::AcqRel) {
        return;
    }
    let Some(update) = ctx.dev.anti_lag_update_amd else {
        return;
    };
    let data = VkAntiLagDataAMD {
        sType: VK_STRUCTURE_TYPE_ANTI_LAG_DATA_AMD,
        pNext: std::ptr::null(),
        mode: VK_ANTI_LAG_MODE_OFF_AMD,
        maxFPS: 0,
        pPresentationInfo: std::ptr::null(),
    };
    // SAFETY: the device is live for the process, `data` outlives the call, and RADV locks its own state.
    unsafe { update(ctx.device, &data) };
    tracing::info!("{reason}");
}

/// The title's frames no longer begin by native low-latency pacing: Reflex, RADV's pacer, and the GPU pacer are off.
pub(crate) fn leave() {
    super::frame_pacer::disable();
    if let Some(ctx) = device_reflex() {
        turn_off_reflex(ctx, "NVIDIA Reflex off (display.frame_start)");
    }
    if let Some(ctx) = device() {
        turn_off_radv(ctx, "AMD Anti-Lag 2 off (display.frame_start)");
    }
}

fn generating() -> bool {
    super::framegen::holds_queue() || super::dlssg::generating()
}

pub(crate) fn input(frame: u64, start: FrameStart) -> bool {
    let Some(ctx) = crate::console_side::context() else {
        return false;
    };
    if start == FrameStart::AntiLag {
        // NVIDIA Reflex (`VK_NV_low_latency2`) works natively both with and without DLSS Frame Generation.
        if let Some(reflex_ctx) = device_reflex() {
            super::frame_pacer::disable();
            if update_reflex_input(reflex_ctx, frame) {
                return true;
            }
        }
        if !generating() && device().is_some() {
            super::frame_pacer::disable();
            update_radv(ctx, VK_ANTI_LAG_STAGE_INPUT_AMD, frame);
            return true;
        }
    }
    if let Some(reflex_ctx) = device_reflex() {
        turn_off_reflex(reflex_ctx, "NVIDIA Reflex off: using the title-frame GPU pacer");
    }
    turn_off_radv(ctx, "AMD Anti-Lag 2 off: using the title-frame GPU pacer");
    let interval = crate::pacing::policy().interval();
    if start == FrameStart::GpuWait {
        super::frame_pacer::wait_for_gpu(ctx, interval)
    } else {
        super::frame_pacer::input(ctx, interval)
    }
}

pub(crate) fn present(frame: u64) {
    if REFLEX_ACTIVE.load(Ordering::Acquire)
        && let Some(ctx) = device_reflex()
    {
        if crate::pacing::frame_start_running() != FrameStart::AntiLag {
            turn_off_reflex(ctx, "NVIDIA Reflex off: pacing mode changed");
        } else if let Some(swapchain) = active_reflex_swapchain() {
            let present_id = frame.max(1);
            REFLEX_PRESENT_ID.store(present_id, Ordering::Release);
            reflex_marker(ctx, swapchain, present_id, VK_LATENCY_MARKER_PRESENT_START_NV);
        }
    }
    if !RADV_PACING.load(Ordering::Acquire) {
        return;
    }
    if let Some(ctx) = device() {
        if generating() || crate::pacing::frame_start_running() != FrameStart::AntiLag {
            turn_off_radv(ctx, "AMD Anti-Lag 2 off: pacing mode changed");
        } else {
            update_radv(ctx, VK_ANTI_LAG_STAGE_PRESENT_AMD, frame);
        }
    }
}

pub(crate) fn present_done() {
    if REFLEX_ACTIVE.load(Ordering::Acquire)
        && let Some(ctx) = device_reflex()
        && let Some(swapchain) = active_reflex_swapchain()
    {
        let present_id = REFLEX_PRESENT_ID.load(Ordering::Acquire);
        if present_id != 0 {
            reflex_marker(ctx, swapchain, present_id, VK_LATENCY_MARKER_PRESENT_END_NV);
        }
    }
    if super::frame_pacer::is_active()
        && let Some(ctx) = crate::console_side::context()
    {
        super::frame_pacer::end_frame(ctx);
    }
}

fn update_radv(ctx: &VkContext, stage: u32, frame: u64) {
    let Some(update) = ctx.dev.anti_lag_update_amd else {
        return;
    };
    let info = VkAntiLagPresentationInfoAMD {
        sType: VK_STRUCTURE_TYPE_ANTI_LAG_PRESENTATION_INFO_AMD,
        pNext: std::ptr::null_mut(),
        stage,
        frameIndex: frame,
    };
    let data = VkAntiLagDataAMD {
        sType: VK_STRUCTURE_TYPE_ANTI_LAG_DATA_AMD,
        pNext: std::ptr::null(),
        mode: VK_ANTI_LAG_MODE_ON_AMD,
        maxFPS: max_fps(crate::pacing::policy().interval()),
        pPresentationInfo: &info,
    };
    // SAFETY: the device is live for the process, `data` and `info` outlive the call, and RADV locks its own state.
    unsafe { update(ctx.device, &data) };
    if !RADV_PACING.swap(true, Ordering::AcqRel) {
        tracing::info!("AMD Anti-Lag 2 on (display.frame_start)");
    }
}

/// Anti-Lag 2's cap for a frame interval of `interval` nanoseconds: its rate to the nearest whole frame a second, 0
/// (no cap) for none.
fn max_fps(interval: u64) -> u32 {
    if interval == 0 {
        return 0;
    }
    ((2_000_000_000 + interval) / (2 * interval)).clamp(1, u64::from(u32::MAX)) as u32
}

/// NVIDIA Reflex's `minimumIntervalUs` for a frame interval of `interval` nanoseconds (0 = uncapped).
fn min_interval_us(interval: u64) -> u32 {
    if interval == 0 {
        return 0;
    }
    ((interval + 500) / 1_000).clamp(1, u64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::{max_fps, min_interval_us};

    #[test]
    fn the_cap_is_the_frame_interval_s_rate_to_the_nearest_whole_frame_a_second() {
        // (case, interval in nanoseconds, maxFPS)
        let cases = [
            (
                "the title's 30 Hz, rounded up to 33,333,334 ns",
                33_333_334,
                30,
            ),
            ("a 33.333 ms setting", 33_333_000, 30),
            ("40 a second", 25_000_000, 40),
            ("7 ms, 142.9 a second", 7_000_000, 143),
            ("no interval: no cap", 0, 0),
        ];
        for (case, interval, want) in cases {
            assert_eq!(max_fps(interval), want, "{case}");
        }
    }

    #[test]
    fn reflex_minimum_interval_us_rounds_nanoseconds() {
        assert_eq!(min_interval_us(0), 0);
        assert_eq!(min_interval_us(16_666_667), 16_667);
        assert_eq!(min_interval_us(8_333_333), 8_333);
        assert_eq!(min_interval_us(100), 1);
    }
}
