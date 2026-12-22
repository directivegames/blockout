//! 3D views drawn with the GPU (or a software stand-in when there is no
//! graphics card): top, iso, a player's eye at a marker, a camera marker, a
//! room from its corner, or a camera anywhere.

use anyhow::{Context as _, Result, anyhow, bail};
use blockout_core::Report;
use blockout_core::geom::{Aabb, build};
use blockout_core::level::{Level, Piece, Role};
use blockout_render::{Camera, Picture, View, render_images};
use glam::{Quat, Vec3};

use crate::ops::RenderArgs;

/// Draws a picture for each of `views`, as PNG bytes.
pub fn render(
    level: &Level,
    views: &[&str],
    report: Option<&Report>,
    args: &RenderArgs,
) -> Result<Vec<Vec<u8>>> {
    let views: Vec<View> = views
        .iter()
        .map(|v| parse_view(level, v))
        .collect::<Result<_>>()?;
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
    let all = render_images(level, &views, &how).map_err(|e| anyhow!(e))?;
    all.iter().map(|rgba| encode_png(w, h, rgba)).collect()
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
        Some(("room", name)) => View::Camera(camera_in(level, name)?),
        _ => {
            bail!(
                "unknown view {view:?}: use plan, plan:<floor>, top, iso, eye, eye:<marker>, \
                 camera:<marker>, room:<name> or at:x,y,z>x,y,z (from a point toward another)"
            )
        }
    })
}

/// A camera in the corner of a room that sees the most of it.
fn camera_in(level: &Level, name: &str) -> Result<Camera> {
    let rooms = level.pieces.iter().filter_map(|p| match p {
        Piece::Room(r) => Some(r),
        _ => None,
    });
    let r = rooms
        .clone()
        .find(|r| r.name == name)
        .with_context(|| format!("no room is named {name:?}"))?;
    let built = build(level);
    let eye = level.player.eye.min(r.h * 0.9);
    let height = (r.h * 0.75).clamp(eye, eye.max(3.0));
    let middle = Vec3::new(r.x, r.y + height * 0.5, r.z);
    let inset = |size: f32| (size / 2.0 - r.wall / 2.0 - 0.4).max(0.0);
    let near = Aabb::new(
        Vec3::new(r.x - r.w / 2.0, r.y, r.z - r.d / 2.0),
        Vec3::new(r.x + r.w / 2.0, r.y + r.h, r.z + r.d / 2.0),
    );
    let solids: Vec<_> = built
        .solids
        .iter()
        .filter(|s| !s.role.see_through() && s.role != Role::Blocker)
        .filter(|s| {
            let b = s.shape.bounds();
            b.min.cmplt(near.max).all() && b.max.cmpgt(near.min).all()
        })
        .collect();
    // How far it sees, in all directions a picture shows.
    let open = |eye: Vec3| -> f32 {
        let to = (middle - eye).with_y(0.0).normalize_or(Vec3::NEG_Z);
        (-4..=4)
            .map(|i| {
                let way = Quat::from_rotation_y((i as f32 * 10.0).to_radians()) * to;
                let far = (0..100).map(|k| k as f32 * 0.25).find(|t| {
                    let p = eye + way * *t;
                    solids.iter().any(|s| s.shape.contains(p))
                });
                far.unwrap_or(25.0)
            })
            .sum()
    };
    let corners = [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)]
        .map(|(x, z)| Vec3::new(r.x + inset(r.w) * x, r.y + height, r.z + inset(r.d) * z));
    let eye = corners
        .into_iter()
        .max_by(|a, b| open(*a).total_cmp(&open(*b)))
        .unwrap_or(middle);
    let d = middle - eye;
    Ok(Camera {
        eye,
        yaw: d.x.atan2(-d.z),
        pitch: d.y.atan2(d.x.hypot(d.z)),
        fov_y: 75f32.to_radians(),
        ortho: None,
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

/// A PNG as a JPEG, which is several times smaller for 3D views.
pub fn jpeg_of(png: &[u8]) -> Result<Vec<u8>> {
    let picture = image::load_from_memory(png).context("PNG")?.to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&picture)
        .context("JPEG")?;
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

    #[test]
    fn a_room_is_seen_from_a_corner_with_nothing_in_front() {
        let mut l = Level::new("t", blockout_core::level::Preset::Fps);
        let all = r#"[{"op":"add","piece":{"kind":"room","name":"hall","w":12,"d":8,"y":4}},
            {"op":"add","piece":{"kind":"block","name":"a","x":5,"z":3,"y":4,"w":2,"d":2,"h":3}},
            {"op":"add","piece":{"kind":"block","name":"b","x":-5,"z":3,"y":4,"w":2,"d":2,"h":3}},
            {"op":"add","piece":{"kind":"block","name":"c","x":5,"z":-3,"y":4,"w":2,"d":2,"h":3}}]"#;
        let all = blockout_core::command::parse(all).unwrap();
        blockout_core::command::apply_all(&mut l, &all).unwrap();
        let View::Camera(c) = parse_view(&l, "room:hall").unwrap() else {
            panic!("a camera");
        };
        assert!(
            c.eye.x < -5.0 && c.eye.z < -3.0 && c.eye.y > 5.0,
            "{:?}",
            c.eye
        );
        assert!(c.pitch < 0.0 && c.yaw.sin() > 0.0, "it looks into the room");
        assert!(parse_view(&l, "room:cellar").is_err());
        l.player.eye = 3.2;
        assert!(parse_view(&l, "room:hall").is_ok(), "a tall player");
    }
}
