//! Draws Blockout levels with wgpu: into the app's window (the app draws
//! its panels on top in the same frame) or into an image without a window.
//!
//! - [`gpu`]: opening the GPU, with or without a window.
//! - [`Camera`]: where the view is and how it looks.
//! - [`Renderer`]: pipelines and buffers; [`Renderer::set_scene`] when the
//!   level changes, [`Renderer::render`] every frame.
//! - [`render_image`]: one picture of a level, for the command line and
//!   agents.

mod camera;
pub mod gpu;
pub mod mannequin;
pub mod readback;
mod renderer;
pub mod scene;
mod textures;

pub use camera::Camera;
pub use renderer::{Backdrop, Renderer, SAMPLE_COUNT};

use blockout_core::check::Report;
use blockout_core::geom::{Aabb, Built, build};
use blockout_core::level::Level;
use blockout_core::light::{Baked, Lights, gives_light};
use blockout_core::material::{Material, Pictures};
use glam::Vec3;

/// A line to draw over the level: a route, a play trail, a problem marker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub a: Vec3,
    pub b: Vec3,
    /// sRGB colour and opacity.
    pub color: [f32; 4],
    /// 0: a thin line. More: a flat strip this many metres wide, drawn on
    /// top.
    pub width: f32,
}

/// A place to stand from the reach check: where, and whether the player
/// can reach it ([`Report::cells`]).
pub type Cell = ([f32; 3], bool);

/// What to draw.
pub struct SceneInput<'a> {
    pub level: &'a Level,
    pub built: &'a Built,
    /// Indices of pieces drawn highlighted, with an outline.
    pub selected: &'a [usize],
    /// Leave ceilings out (for views from above).
    pub hide_ceilings: bool,
    /// Leave blockers out. The realistic look never shows them.
    pub hide_blockers: bool,
    /// Extra lines: routes, trails, problem markers.
    pub lines: &'a [Line],
    /// Places to stand from the reach check ([`Report::cells`]) and the
    /// cell size: reachable ones tinted green, the others red.
    pub cells: Option<(&'a [Cell], f32)>,
    /// Draw markers and notes.
    pub show_markers: bool,
    /// What is around the level.
    pub backdrop: Backdrop,
    /// Sun, shadows, sky and surfaces instead of the flat drawing look.
    pub realistic: bool,
    /// Leave the lifts out: play mode draws them where they are.
    pub hide_lifts: bool,
    /// Where the pictures of materials are. `None` draws every piece in the
    /// colour of its role.
    pub pictures: Option<&'a Pictures>,
    /// The light of lamps, from [`light_level`] for the same level, in the
    /// realistic look.
    pub light: Option<&'a Baked>,
}

/// Which way an image looks at the level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum View {
    /// An angled overview from the south-west.
    Iso,
    /// Straight down, flat, north up.
    Top,
    /// What a player standing at `pos` (feet) sees, looking `yaw_deg`
    /// clockwise from north and `pitch_deg` up.
    Eye {
        pos: Vec3,
        yaw_deg: f32,
        pitch_deg: f32,
    },
    Camera(Camera),
}

/// The colour routes are drawn in, sRGB.
pub const ROUTE_COLOR: [f32; 4] = [0.0, 0.78, 0.95, 0.95];
/// The colour problem markers are drawn in, sRGB.
pub const PROBLEM_COLOR: [f32; 4] = [0.95, 0.12, 0.1, 0.95];

/// Lines for a check report: the route from start to goal and a red post
/// at every problem that has a place.
pub fn report_lines(report: &Report) -> Vec<Line> {
    let mut lines = Vec::new();
    if let Some(route) = &report.route {
        for w in route.points.windows(2) {
            let lift = Vec3::Y * 0.08;
            lines.push(Line {
                a: Vec3::from(w[0]) + lift,
                b: Vec3::from(w[1]) + lift,
                color: ROUTE_COLOR,
                width: 0.18,
            });
        }
    }
    for p in &report.problems {
        if let Some(at) = p.at {
            let at = Vec3::from(at);
            lines.push(Line {
                a: at,
                b: at + Vec3::Y * 2.4,
                color: PROBLEM_COLOR,
                width: 0.14,
            });
        }
    }
    lines
}

/// The camera for `view` on a target of the given width / height.
pub fn camera_for(view: &View, level: &Level, built: &Built, aspect: f32) -> Camera {
    let bounds = built
        .bounds
        .unwrap_or(Aabb::new(Vec3::splat(-5.0), Vec3::splat(5.0)));
    match *view {
        View::Iso => Camera::iso_fit(&bounds, aspect),
        View::Top => Camera::top_fit(&bounds, aspect),
        View::Eye {
            pos,
            yaw_deg,
            pitch_deg,
        } => Camera {
            eye: pos + Vec3::Y * level.player.eye,
            yaw: yaw_deg.to_radians(),
            pitch: pitch_deg.to_radians(),
            fov_y: 70f32.to_radians(),
            ortho: None,
        },
        View::Camera(c) => c,
    }
}

const IMAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// How [`render_image`] draws.
#[derive(Default, Clone, Copy)]
pub struct Picture<'a> {
    pub width: u32,
    pub height: u32,
    /// Draw its route, problems and places to stand.
    pub report: Option<&'a Report>,
    pub hide_blockers: bool,
    /// Draw materials, from here.
    pub pictures: Option<&'a Pictures>,
    /// As play mode shows it: sun, sky and the light of lamps, without
    /// markers, notes and the report.
    pub light: bool,
}

/// Draws one picture of `level` without a window: RGBA8 rows, packed.
pub fn render_image(level: &Level, view: &View, how: &Picture) -> Result<Vec<u8>, String> {
    let mut all = render_images(level, std::slice::from_ref(view), how)?;
    Ok(all.remove(0))
}

/// Draws one picture for each of `views`, all of the same size. Faster than
/// one by one: the light of lamps is worked out once.
pub fn render_images(level: &Level, views: &[View], how: &Picture) -> Result<Vec<Vec<u8>>, String> {
    let gpu = gpu::open()?;
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, IMAGE_FORMAT);
    // With ceilings and without.
    let mut lit = [None, None];
    let draw = |view| draw_image(level, view, how, &gpu, &mut renderer, &mut lit);
    views.iter().map(draw).collect()
}

fn draw_image(
    level: &Level,
    view: &View,
    how: &Picture,
    gpu: &gpu::Gpu,
    renderer: &mut Renderer,
    lit: &mut [Option<Lit>; 2],
) -> Result<Vec<u8>, String> {
    let Picture {
        width,
        height,
        pictures,
        light,
        ..
    } = *how;
    let report = how.report.filter(|_| !light);
    // Seen from a player's eyes, the marker the player stands on would
    // fill the view: leave it out.
    let trimmed;
    let level = match view {
        View::Eye { pos, .. } => {
            trimmed = without_markers_at(level, *pos);
            &trimmed
        }
        _ => level,
    };
    let size = (width.max(1), height.max(1));
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("image"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: IMAGE_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target = texture.create_view(&Default::default());
    let built = build(level);
    let lines = report.map(report_lines).unwrap_or_default();
    let hide_ceilings = !matches!(view, View::Eye { .. } | View::Camera(_));
    let shown = Shown {
        ceilings: !hide_ceilings,
        lifts: true,
    };
    let lit = &mut lit[usize::from(hide_ceilings)];
    if light && gives_light(level) && lit.is_none() {
        *lit = Some(light_shown(level, &built, pictures, shown));
    }
    renderer.set_scene(
        &gpu.device,
        &gpu.queue,
        &SceneInput {
            level,
            built: &built,
            selected: &[],
            hide_ceilings,
            hide_blockers: how.hide_blockers || light,
            lines: &lines,
            cells: report.map(|r| (r.cells.as_slice(), r.cell)),
            show_markers: !light,
            backdrop: Backdrop::default(),
            realistic: light,
            hide_lifts: false,
            pictures,
            light: lit.as_ref().map(|l| &l.baked),
        },
    );
    let aspect = size.0 as f32 / size.1 as f32;
    let camera = camera_for(view, level, &built, aspect);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    renderer.render(
        &gpu.device,
        &gpu.queue,
        &mut encoder,
        &target,
        size,
        [0.0, 0.0, size.0 as f32, size.1 as f32],
        &camera,
    );
    gpu.queue.submit(Some(encoder.finish()));
    readback::read(&gpu.device, &gpu.queue, &texture, size)
}

/// The light of a level's lamps, worked out for play mode.
pub struct Lit {
    pub baked: Baked,
    lights: Lights,
}

impl Lit {
    /// The light on something in the air at `p`: red, green and blue, and
    /// how much of the sky it sees.
    pub fn at(&self, p: Vec3) -> glam::Vec4 {
        glam::Vec4::from(self.lights.at(p)) + self.baked.bounce.at(p).extend(0.0)
    }
}

/// Works out the light in `level` as play mode draws it, with the materials
/// from `pictures` or in plain colours. Takes from a moment to some seconds.
pub fn light_level(level: &Level, built: &Built, pictures: Option<&Pictures>) -> Lit {
    let shown = Shown {
        ceilings: true,
        lifts: false,
    };
    light_shown(level, built, pictures, shown)
}

/// Which parts are in the scene that gets the light. Light fits only the
/// scene it was worked out for.
#[derive(Clone, Copy)]
struct Shown {
    ceilings: bool,
    lifts: bool,
}

fn light_shown(level: &Level, built: &Built, pictures: Option<&Pictures>, shown: Shown) -> Lit {
    let none = Pictures::default();
    let color = |m: &Material| textures::light_color(pictures.unwrap_or(&none), m);
    let lights = Lights::new(level, built, color);
    let geometry = scene::build(&SceneInput {
        level,
        built,
        selected: &[],
        hide_ceilings: !shown.ceilings,
        hide_blockers: true,
        lines: &[],
        cells: None,
        show_markers: false,
        backdrop: Backdrop::default(),
        realistic: true,
        hide_lifts: !shown.lifts,
        pictures,
        light: None,
    });
    Lit {
        baked: geometry.bake(&lights),
        lights,
    }
}

/// `level` without the markers standing where a player at `pos` is.
fn without_markers_at(level: &Level, pos: Vec3) -> Level {
    let reach = level.player.radius + 0.3;
    let mut out = level.clone();
    out.pieces.retain(|p| match p {
        blockout_core::level::Piece::Marker(m) => {
            let d = Vec3::new(m.x, m.y, m.z) - pos;
            glam::Vec2::new(d.x, d.z).length() > reach || d.y.abs() > level.player.height
        }
        _ => true,
    });
    out
}

/// Saves RGBA8 pixels as a PNG file.
pub fn save_png(
    path: &std::path::Path,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), String> {
    image::save_buffer(path, rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockout_core::level::{
        Block, Dir, Lamp, Marker, MarkerType, Opening, Piece, Preset, Ramp, Role, Room, Stairs,
    };

    /// Some GPU drivers crash when devices open at the same time.
    static GPU_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Two rooms joined by a door, a ramp, stairs onto a platform, cover and
    /// markers.
    pub fn sample() -> Level {
        let mut l = Level::new("Sample", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "hall".into(),
            w: 12.0,
            d: 10.0,
            ..Room::default()
        }));
        l.pieces.push(Piece::Room(Room {
            name: "yard".into(),
            x: 11.0,
            w: 10.0,
            d: 10.0,
            ..Room::default()
        }));
        l.pieces.push(Piece::Opening(Opening {
            name: "door".into(),
            room: "yard".into(),
            side: Dir::West,
            ..Opening::default()
        }));
        l.pieces.push(Piece::Opening(Opening {
            name: "window".into(),
            room: "hall".into(),
            side: Dir::South,
            offset: -2.0,
            width: 2.0,
            height: 1.2,
            sill: 1.0,
        }));
        l.pieces.push(Piece::Block(Block {
            name: "platform".into(),
            x: 13.0,
            z: -3.0,
            w: 4.0,
            d: 3.0,
            h: 2.0,
            ..Block::default()
        }));
        l.pieces.push(Piece::Stairs(Stairs {
            name: "stairs".into(),
            x: 9.75,
            z: -3.0,
            w: 2.5,
            d: 1.5,
            h: 2.0,
            up: Dir::East,
            ..Stairs::default()
        }));
        l.pieces.push(Piece::Ramp(Ramp {
            name: "ramp".into(),
            x: -3.0,
            z: 2.0,
            w: 2.0,
            d: 4.0,
            h: 1.0,
            up: Dir::North,
            ..Ramp::default()
        }));
        for (i, (x, z)) in [(2.0, 2.0), (4.0, -1.0), (12.0, 3.0)].iter().enumerate() {
            l.pieces.push(Piece::Block(Block {
                name: format!("cover_{i}"),
                x: *x,
                z: *z,
                w: 2.0,
                d: 0.5,
                h: 1.0,
                role: Role::Cover,
                ..Block::default()
            }));
        }
        l.pieces.push(Piece::Marker(Marker {
            name: "start".into(),
            marker: MarkerType::Start,
            x: -4.0,
            z: -3.0,
            facing: 90.0,
            ..Marker::default()
        }));
        l.pieces.push(Piece::Marker(Marker {
            name: "goal".into(),
            marker: MarkerType::Goal,
            x: 13.0,
            y: 2.0,
            z: -3.0,
            ..Marker::default()
        }));
        l.pieces.push(Piece::Marker(Marker {
            name: "enemy".into(),
            marker: MarkerType::Enemy,
            x: 12.0,
            z: 2.0,
            facing: 270.0,
            ..Marker::default()
        }));
        l
    }

    fn picture(width: u32, height: u32) -> Picture<'static> {
        Picture {
            width,
            height,
            ..Picture::default()
        }
    }

    #[test]
    fn the_edges_of_what_is_behind_a_wall_do_not_show_through_it() {
        let _turn = GPU_TURN.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = gpu::open() {
            eprintln!("no GPU, skipped: {e}");
            return;
        }
        let block = |name: &str, [y, z]: [f32; 2], size: [f32; 3]| {
            Piece::Block(Block {
                name: name.into(),
                y,
                z,
                w: size[0],
                h: size[1],
                d: size[2],
                ..Block::default()
            })
        };
        let eye = View::Eye {
            pos: Vec3::ZERO,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
        };
        let mut level = Level::new("t", Preset::Fps);
        level
            .pieces
            .push(block("wall", [0.0, -12.0], [60.0, 30.0, 0.25]));
        // The ground is as large as the level.
        level
            .pieces
            .push(block("far", [0.0, -20.0], [1.0, 1.0, 1.0]));
        let draw = |l: &Level| render_image(l, &eye, &picture(320, 200)).unwrap();
        let before = draw(&level);
        level
            .pieces
            .push(block("torch", [1.0, -12.3], [0.3, 0.6, 0.2]));
        assert!(draw(&level) == before, "it shows through");
    }

    #[test]
    fn a_picture_with_light_shows_the_lamps() {
        let _turn = GPU_TURN.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = gpu::open() {
            eprintln!("no GPU, skipped: {e}");
            return;
        }
        let mut level = Level::new("t", Preset::Fps);
        level.pieces.push(Piece::Room(Room {
            name: "cellar".into(),
            ceiling: true,
            ..Room::default()
        }));
        let mut draw = |lamp: f32| {
            level.pieces.truncate(1);
            // Its platform is in the picture too.
            level.pieces.push(Piece::Lift(blockout_core::level::Lift {
                name: "lift".into(),
                x: 2.0,
                ..Default::default()
            }));
            level.pieces.push(Piece::Lamp(Lamp {
                name: "bulb".into(),
                x: lamp,
                y: 2.0,
                ..Lamp::default()
            }));
            let eye = View::Eye {
                pos: Vec3::new(0.0, 0.0, 3.0),
                yaw_deg: 0.0,
                pitch_deg: 0.0,
            };
            let how = Picture {
                light: true,
                ..picture(160, 100)
            };
            let px = render_image(&level, &eye, &how).unwrap();
            px.iter().map(|v| u64::from(*v)).sum::<u64>()
        };
        assert!(draw(0.0) > draw(30.0) * 11 / 10);
    }

    #[test]
    fn a_level_renders_headless() {
        let _turn = GPU_TURN.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = gpu::open() {
            eprintln!("no GPU, skipped: {e}");
            return;
        }
        let level = sample();
        let report = blockout_core::check::check(&level);
        let out = std::env::var_os("BLOCKOUT_RENDER_SAMPLES").map(std::path::PathBuf::from);
        for (name, view) in [("iso", View::Iso), ("top", View::Top)] {
            let px = {
                let how = Picture {
                    report: Some(&report),
                    ..picture(640, 400)
                };
                render_image(&level, &view, &how).unwrap()
            };
            assert_eq!(px.len(), 640 * 400 * 4);
            let first = &px[0..4];
            assert!(
                px.chunks(4).any(|p| p != first),
                "the {name} image is all one colour"
            );
            if let Some(dir) = &out {
                save_png(&dir.join(format!("sample-{name}.png")), 640, 400, &px).unwrap();
            }
        }
        let eye = View::Eye {
            pos: Vec3::new(-4.0, 0.0, -3.0),
            yaw_deg: 90.0,
            pitch_deg: -5.0,
        };
        let px = render_image(&level, &eye, &picture(320, 200)).unwrap();
        if let Some(dir) = &out {
            save_png(&dir.join("sample-eye.png"), 320, 200, &px).unwrap();
        }
    }

    #[test]
    fn a_hidden_blocker_leaves_the_picture_as_if_it_were_not_there() {
        let _turn = GPU_TURN.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = gpu::open() {
            eprintln!("no GPU, skipped: {e}");
            return;
        }
        let mut level = sample();
        let eye = View::Eye {
            pos: Vec3::new(-4.0, 0.0, -3.0),
            yaw_deg: 90.0,
            pitch_deg: -5.0,
        };
        let draw = |level: &Level, hide_blockers| {
            let how = Picture {
                hide_blockers,
                ..picture(160, 100)
            };
            render_image(level, &eye, &how).unwrap()
        };
        let before = draw(&level, false);
        level.pieces.push(Piece::Block(Block {
            name: "clip".into(),
            x: -2.0,
            z: -3.0,
            role: Role::Blocker,
            ..Block::default()
        }));
        assert_ne!(draw(&level, false), before);
        assert_eq!(draw(&level, true), before);
    }

    #[test]
    fn a_material_shows_its_picture_and_a_missing_one_does_not_stop_the_rest() {
        let _turn = GPU_TURN.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = gpu::open() {
            eprintln!("no GPU, skipped: {e}");
            return;
        }
        let mut red = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 10, 10, 255]))
            .write_to(&mut red, image::ImageFormat::Png)
            .unwrap();
        let mut pictures = Pictures::default();
        pictures
            .kept
            .insert("textures/red.png".into(), red.into_inner());
        let mut level = Level::new("t", Preset::Fps);
        for (name, image) in [("red", "textures/red.png"), ("lost", "textures/lost.png")] {
            level.materials.push(blockout_core::Material {
                name: name.into(),
                image: image.into(),
                ..Default::default()
            });
        }
        level.pieces.push(Piece::Block(Block {
            name: "wall".into(),
            z: -5.0,
            w: 20.0,
            h: 8.0,
            d: 1.0,
            ..Block::default()
        }));
        let eye = View::Eye {
            pos: Vec3::ZERO,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
        };
        // The middle of the image: how much red it has over green.
        let red = |level: &Level, pictures| {
            let how = Picture {
                pictures,
                ..picture(160, 100)
            };
            let px = render_image(level, &eye, &how).unwrap();
            let at = (50 * 160 + 80) * 4;
            i32::from(px[at]) - i32::from(px[at + 1])
        };
        let mut wear = |name: &str| {
            let Piece::Block(b) = &mut level.pieces[0] else {
                panic!()
            };
            b.skins = vec![blockout_core::Skin {
                material: name.into(),
                ..Default::default()
            }];
            level.clone()
        };
        let level = wear("red");
        assert!(red(&level, Some(&pictures)) > 60);
        assert!(red(&level, None) < 30, "materials are off");
        assert!(red(&wear("lost"), Some(&pictures)) < 60);
    }

    /// A room without a window, with the player inside it in play mode.
    fn draw_dark_room(gpu: &gpu::Gpu, level: &Level, lit: Option<&Lit>) -> f32 {
        let size = (160, 100);
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: IMAGE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let built = build(level);
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, IMAGE_FORMAT);
        renderer.set_scene(
            &gpu.device,
            &gpu.queue,
            &SceneInput {
                level,
                built: &built,
                selected: &[],
                hide_ceilings: false,
                hide_blockers: true,
                lines: &[],
                cells: None,
                show_markers: false,
                backdrop: Backdrop::default(),
                realistic: true,
                hide_lifts: false,
                pictures: None,
                light: lit.map(|l| &l.baked),
            },
        );
        let eye = View::Eye {
            pos: Vec3::new(0.0, 0.0, 4.0),
            yaw_deg: 0.0,
            pitch_deg: 0.0,
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        renderer.render(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &texture.create_view(&Default::default()),
            size,
            [0.0, 0.0, size.0 as f32, size.1 as f32],
            &camera_for(&eye, level, &built, 1.6),
        );
        gpu.queue.submit(Some(encoder.finish()));
        let px = readback::read(&gpu.device, &gpu.queue, &texture, size).unwrap();
        let sum: f32 = px.chunks(4).map(|p| f32::from(p[0])).sum();
        sum / (size.0 * size.1) as f32
    }

    #[test]
    fn a_lamp_lights_a_room_without_windows_and_a_wall_keeps_it_out() {
        let _turn = GPU_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let gpu = match gpu::open() {
            Ok(gpu) => gpu,
            Err(e) => {
                eprintln!("no GPU, skipped: {e}");
                return;
            }
        };
        let room = |lamp_x: f32| {
            let mut l = Level::new("t", Preset::Fps);
            l.pieces.push(Piece::Room(Room {
                name: "cellar".into(),
                w: 10.0,
                d: 10.0,
                ceiling: true,
                ..Room::default()
            }));
            l.pieces.push(Piece::Lamp(Lamp {
                name: "bulb".into(),
                x: lamp_x,
                y: 2.0,
                ..Lamp::default()
            }));
            let lit = light_level(&l, &build(&l), None);
            draw_dark_room(&gpu, &l, Some(&lit))
        };
        let (inside, outside) = (room(0.0), room(20.0));
        assert!(inside > outside * 1.5, "{inside} and {outside}");
        assert!(outside > 1.0, "never quite dark: {outside}");
    }
}
