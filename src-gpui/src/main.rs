#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
#[global_allocator]
static ALLOCATOR: argus_native::CountingAllocator = argus_native::CountingAllocator::new();

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    ALLOCATOR.register();
    argus_native::run()
}

#[cfg(target_os = "linux")]
mod chrome;
#[cfg(target_os = "linux")]
mod easing;
#[cfg(target_os = "linux")]
mod icon_pose;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod logo;
#[cfg(target_os = "linux")]
mod product_theme;

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux::run()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("This build supports Windows and Linux");
}
