//! GPU device setup, for a window and without one.

use std::sync::Arc;

pub struct Gpu {
    /// Kept alive with the surfaces and devices made from it.
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// The backends to try, one at a time: setting up several at once costs
/// start-up time for nothing. On Windows, Vulkan first, then DX12 (no Vulkan
/// driver). Elsewhere the build has one backend. `WGPU_BACKEND` overrides.
fn backend_order() -> Vec<wgpu::Backends> {
    if cfg!(windows) && wgpu::Backends::from_env().is_none() {
        vec![wgpu::Backends::VULKAN, wgpu::Backends::DX12]
    } else {
        vec![wgpu::InstanceDescriptor::new_without_display_handle_from_env().backends]
    }
}

fn instance_with(backends: wgpu::Backends) -> wgpu::Instance {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = backends;
    wgpu::Instance::new(desc)
}

/// Opens the GPU without a window: for images, and for the window while it
/// is being made (see [`for_window`]). With no hardware adapter it falls back
/// to a software one (WARP on Windows, lavapipe on Linux), so images can be
/// drawn on build servers.
pub fn open() -> Result<Gpu, String> {
    let mut error = String::from("no GPU backend");
    for fallback in [false, true] {
        for backends in backend_order() {
            match pollster::block_on(open_async(instance_with(backends), None, fallback)) {
                Ok(gpu) => return Ok(gpu),
                Err(e) => error = e,
            }
        }
    }
    Err(error)
}

/// The GPU and a surface for `window`: `early` (from [`open`], started
/// before the window existed) if it can draw in the window, else the first
/// backend with an adapter that can.
pub fn for_window(
    early: Result<Gpu, String>,
    window: Arc<winit::window::Window>,
) -> Result<(Gpu, wgpu::Surface<'static>), String> {
    if let Ok(gpu) = early
        && let Ok(surface) = gpu.instance.create_surface(window.clone())
        && gpu.adapter.is_surface_supported(&surface)
    {
        return Ok((gpu, surface));
    }
    let mut error = String::from("no GPU backend");
    for fallback in [false, true] {
        for backends in backend_order() {
            let instance = instance_with(backends);
            let surface = match instance.create_surface(window.clone()) {
                Ok(surface) => surface,
                Err(e) => {
                    error = format!("cannot create a drawing surface: {e}");
                    continue;
                }
            };
            match pollster::block_on(open_async(instance, Some(&surface), fallback)) {
                Ok(gpu) => return Ok((gpu, surface)),
                Err(e) => error = e,
            }
        }
    }
    Err(error)
}

async fn open_async(
    instance: wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
    fallback: bool,
) -> Result<Gpu, String> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface,
            force_fallback_adapter: fallback,
            apply_limit_buckets: false,
        })
        .await
        .map_err(|e| {
            if cfg!(target_os = "linux") {
                format!(
                    "no suitable GPU adapter: {e}. Blockout needs Vulkan; install your \
                     graphics driver's Vulkan support (on Ubuntu or Debian: mesa-vulkan-drivers)"
                )
            } else {
                format!("no suitable GPU adapter: {e}")
            }
        })?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("blockout"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        })
        .await
        .map_err(|e| format!("cannot open GPU device: {e}"))?;
    Ok(Gpu {
        instance,
        adapter,
        device,
        queue,
    })
}
