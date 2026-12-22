//! 3D views drawn with the GPU (or a software stand-in when there is no
//! graphics card): top, iso, a player's eye at a marker, a camera marker, or
//! a camera anywhere.

use anyhow::{Context as _, Result, anyhow, bail};
use blockout_core::Report;
use blockout_core::level::Level;
use blockout_render::{Camera, Picture, View, render_image};
use glam::Vec3;

use crate::ops::RenderArgs;

pub fn render(level: &Level, report: Option<&Report>, args: &RenderArgs) -> Result<Vec<u8>> {
    let view = parse_view(level, &args.view)?;
    let (w, h) = if args.width == 0 || args.height == 0 {
        (1280, 800)
    } else {
        (args.width, args.height)
    };
    let how = Picture {
        width: w,
        height: h,
        report,
        hide_blockers: !args.blockers,
        pictures: args.pictures.as_ref(),
        light: args.light,
    };
    let rgba = render_image(level, &view, &how).map_err(|e| anyhow!(e))?;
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
            // Any marker works: the camera sits at its feet.
            let m = marker(name)?;
            View::Camera(Camera {
                eye: Vec3::new(m.x, m.y, m.z),
                yaw: m.facing.to_radians(),
                pitch: m.pitch.to_radians(),
                fov_y: 70f32.to_radians(),
                ortho: None,
            })
        }
        Some(("at", place)) => View::Camera(camera_at(place)?),
        _ => {
            bail!(
                "unknown view {view:?}: use plan, top, iso, eye, eye:<marker>, camera:<marker> or \
                 at:x,y,z>x,y,z (from a point toward another)"
            )
        }
    })
}

/// A camera from `x,y,z>x,y,z` (from a point toward another) or
/// `x,y,z,facing,pitch`.
fn camera_at(place: &str) -> Result<Camera> {
    let wrong = || {
        anyhow!(
            "view at:{place} wants x,y,z>x,y,z (from a point toward another) or \
             x,y,z,facing,pitch (degrees clockwise from north, and up)"
        )
    };
    let numbers = |s: &str| -> Result<Vec<f32>> {
        s.split(',')
            .map(|v| v.trim().parse::<f32>().map_err(|_| wrong()))
            .collect()
    };
    let (eye, yaw, pitch) = match place.split_once('>') {
        Some((from, to)) => {
            let (&[x, y, z], &[tx, ty, tz]) = (&numbers(from)?[..], &numbers(to)?[..]) else {
                return Err(wrong());
            };
            let d = Vec3::new(tx - x, ty - y, tz - z);
            let flat = d.x.hypot(d.z);
            (Vec3::new(x, y, z), d.x.atan2(-d.z), d.y.atan2(flat))
        }
        None => match numbers(place)?[..] {
            [x, y, z] => (Vec3::new(x, y, z), 0.0, 0.0),
            [x, y, z, facing] => (Vec3::new(x, y, z), facing.to_radians(), 0.0),
            [x, y, z, facing, pitch] => {
                let turn = (facing.to_radians(), pitch.to_radians());
                (Vec3::new(x, y, z), turn.0, turn.1)
            }
            _ => return Err(wrong()),
        },
    };
    Ok(Camera {
        eye,
        yaw,
        pitch,
        fov_y: 70f32.to_radians(),
        ortho: None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_looks_from_a_point_toward_another() {
        let c = camera_at("1, 2, 3 > 11, 2, 3").unwrap();
        assert_eq!(c.eye, Vec3::new(1.0, 2.0, 3.0));
        assert!(c.forward().distance(Vec3::X) < 1e-5, "{}", c.forward());
        let down = camera_at("0,5,0>0,0,-5").unwrap();
        assert!((down.pitch.to_degrees() + 45.0).abs() < 1e-3);
        let turned = camera_at("0,0,0,180,10").unwrap();
        assert!(turned.forward().z > 0.9);
        assert!(camera_at("1,2").is_err());
        assert!(camera_at("a,b,c>1,2,3").is_err());
    }
}
