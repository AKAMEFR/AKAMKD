use crate::vk::ffi::{
    VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, VK_BUFFER_USAGE_TRANSFER_DST_BIT,
    VK_BUFFER_USAGE_TRANSFER_SRC_BIT, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
    VK_MEMORY_PROPERTY_HOST_CACHED_BIT, VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
    VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
};
use crate::vk::{VkBufferAlloc, VkContext};
use pengvin_probe::Mutex;

pub(super) enum Usage {
    Paint,
    Scratch,
    Readback,
    Values,
}

pub(super) struct Pool {
    usage: Usage,
    idle: Mutex<Idle>,
    #[cfg(windows)]
    register: std::sync::Once,
}

struct Idle {
    buffers: Vec<VkBufferAlloc>,
    bytes: u64,
    limit: u64,
}

// Only pools used by this process are visited by the maintenance worker.
#[cfg(windows)]
static POOLS: std::sync::Mutex<Vec<&'static Pool>> = std::sync::Mutex::new(Vec::new());

#[cfg(windows)]
pub(super) fn trim_idle(host_limit: u64, device_limit: u64) {
    let pools = POOLS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for pool in pools {
        let limit = if matches!(pool.usage, Usage::Scratch) { device_limit } else { host_limit };
        let mut retired = Vec::new();
        {
            let Ok(mut idle) = pool.idle.try_lock() else { continue };
            idle.limit = limit.min(Pool::BYTES);
            // Bound lock duration and spread driver frees across maintenance ticks.
            while idle.bytes > idle.limit && retired.len() < 8 {
                let Some((index, _)) = idle.buffers.iter().enumerate().max_by_key(|(_, b)| b.size) else { break };
                retired.push(idle.remove(index));
            }
        }
        drop(retired);
    }
}

impl Idle {
    fn remove(&mut self, index: usize) -> VkBufferAlloc {
        let held = self.buffers.swap_remove(index);
        self.bytes -= held.size;
        held
    }
}

pub(super) struct Pooled {
    pool: &'static Pool,
    held: Option<VkBufferAlloc>,
}

impl std::ops::Deref for Pooled {
    type Target = VkBufferAlloc;

    fn deref(&self) -> &VkBufferAlloc {
        self.held.as_ref().unwrap()
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        if let Some(buffer) = self.held.take() {
            self.pool.give(buffer);
        }
    }
}

impl Pool {
    const BYTES: u64 = 64 << 20;

    pub(super) const fn new(usage: Usage) -> Self {
        Self {
            usage,
            idle: Mutex::new(Idle { buffers: Vec::new(), bytes: 0, limit: Self::BYTES }),
            #[cfg(windows)]
            register: std::sync::Once::new(),
        }
    }

    fn screen(&self) -> bool {
        matches!(self.usage, Usage::Paint | Usage::Scratch)
    }

    pub(super) fn take(&'static self, ctx: &'static VkContext, bytes: u64) -> Option<Pooled> {
        #[cfg(windows)]
        self.register.call_once(|| POOLS.lock().unwrap_or_else(|e| e.into_inner()).push(self));
        let size = if self.screen() { bytes } else { bytes.max(4096) };
        let max = if self.screen() { size } else { size.saturating_mul(2) };
        let reused = {
            let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
            let mut slot = None;
            let mut best = max;
            for (i, buffer) in idle.buffers.iter().enumerate() {
                if buffer.size < size || buffer.size > best || !buffer.belongs_to(ctx) { continue; }
                slot = Some(i);
                best = buffer.size;
                if best == size { break; }
            }
            slot.map(|i| idle.remove(i))
        };
        if matches!(self.usage, Usage::Readback) {
            super::readback::count_reuse(reused.is_some());
        }
        let buffer = reused.or_else(|| self.allocate(ctx, size))?;
        Some(Pooled { pool: self, held: Some(buffer) })
    }

    fn allocate(&self, ctx: &'static VkContext, size: u64) -> Option<VkBufferAlloc> {
        let mut usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT;
        if self.screen() {
            usage |= VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
        }
        if matches!(self.usage, Usage::Scratch) {
            return ctx.create_buffer(size, usage, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, false).ok();
        }
        let addressed = matches!(self.usage, Usage::Values);
        let host = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        ctx.create_buffer(size, usage, host | VK_MEMORY_PROPERTY_HOST_CACHED_BIT, addressed)
            .or_else(|_| ctx.create_buffer(size, usage, host, addressed))
            .ok()
            .filter(|b| !b.mapped.is_null() && (!addressed || b.device_address != 0))
    }

    fn give(&self, buffer: VkBufferAlloc) {
        let mut evicted = Vec::new();
        let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        // A one-off large request should not flush the reusable buffers. If the
        // budget just fell, leave eviction of the old idle set to the worker.
        if buffer.size > idle.limit || idle.bytes > idle.limit { return; }
        if self.screen() {
            while idle.buffers.len() >= 16 || idle.bytes + buffer.size > idle.limit {
                let old = idle.buffers.remove(0);
                idle.bytes -= old.size;
                evicted.push(old);
            }
        } else if idle.buffers.len() >= 128 || buffer.size > idle.limit - idle.bytes {
            return;
        }
        idle.bytes += buffer.size;
        idle.buffers.push(buffer);
    }
}
