//! 3D views drawn with the GPU (or a software stand-in when there is no
//! graphics card): top, iso, a player's eye at a marker, a camera marker.

use anyhow::{Context as _, Result, anyhow, bail};
use blockout_core::Report;
use blockout_core::level::{Level, MarkerType};
use blockout_render::{Camera, View, render_image};
use glam::Vec3;

use crate::ops::RenderArgs;

pub fn render(level: &Level, report: Option<&Report>, args: &RenderArgs) -> Result<Vec<u8>> {
    let view = parse_view(level, &args.view)?;
    let (w, h) = if args.width == 0 || args.height == 0 {
        (1280, 800)
    } else {
        (args.width, args.height)
    };
    let rgba = render_image(
        level,
        report,
        &view,
        !args.blockers,
        args.pictures.as_ref(),
        w,
        h,
    )
    .map_err(|e| anyhow!(e))?;
    encode_png(w, h, &rgba)
}

pub fn parse_view(level: &Level, view: &str) -> Result<View> {
    let marker = |name: &str| {
        level
            .markers()
            .find(|m| m.name == name)
            .with_context(|| format!("no marker is named {name:?}"))
    };
    Ok(match view.split_once(':') {
        None if view == "iso" => View::Iso,
        None if view == "top" => View::Top,
        None if view == "eye" => {
            let m = level.start().context("the level has no start marker")?;
            View::Eye {
                pos: Vec3::new(m.x, m.y, m.z),
                yaw_deg: m.facing,
                pitch_deg: 0.0,
            }
        }
        Some(("eye", name)) => {
            let m = marker(name)?;
            View::Eye {
                pos: Vec3::new(m.x, m.y, m.z),
                yaw_deg: m.facing,
                pitch_deg: m.pitch,
            }
        }
        Some(("camera", name)) => {
            let m = marker(name)?;
            if m.marker != MarkerType::Camera {
                // Any marker works: the camera sits at its feet.
            }
            View::Camera(Camera {
                eye: Vec3::new(m.x, m.y, m.z),
                yaw: m.facing.to_radians(),
                pitch: m.pitch.to_radians(),
                fov_y: 70f32.to_radians(),
                ortho: None,
            })
        }
        _ => {
            bail!("unknown view {view:?}: use plan, top, iso, eye, eye:<marker> or camera:<marker>")
        }
    })
}

pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        use image::ImageEncoder as _;
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
            .context("PNG")?;
    }
    Ok(out)
}
