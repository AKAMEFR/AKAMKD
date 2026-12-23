//! GPU-independent tests compiled with rustc --test on the Windows runner.
//! Import the production code directly so CI cannot drift to a second implementation.
#![allow(dead_code)]

#[path = "../crates/akamkd-vk/src/vk/arena/reclaim.rs"]
mod reclaim;
#[path = "../crates/akamkd-gpu/src/d3d12x/host_textures/staging/idle.rs"]
mod idle;
#[path = "../crates/akamkd-vk/src/vk/texture_heap/ranges.rs"]
mod ranges;
