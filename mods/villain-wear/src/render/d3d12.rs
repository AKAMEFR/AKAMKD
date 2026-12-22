//! Minimal `d3d12` mode enum shim for AKAMKD (actual compositing runs on Vulkan via `akamkd-gpu`).

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Off,
    SolidRect { x: u32, y: u32, w: u32, h: u32, rgba: [f32; 4] },
    Canvas,
}
