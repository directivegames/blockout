//! Draws the mannequin's movement into one picture, for whoever changes it:
//! one row for each way to move, one moment of it after the other.
//!
//! cargo run -p blockout-render --example mannequin -- target/mannequin.png [front]

use blockout_core::geom::build;
use blockout_core::level::Level;
use blockout_render::mannequin::{Mannequin, Motion};
use blockout_render::scene::Tris;
use blockout_render::{Backdrop, Camera, Renderer, SceneInput, gpu, readback, save_png};
use glam::Vec3;

const COLUMNS: usize = 9;
const APART: f32 = 1.9;
const DT: f32 = 1.0 / 60.0;

fn main() {
    let out = std::env::args().nth(1).expect("the picture's name");
    let front = std::env::args().nth(2).is_some_and(|a| a == "front");
    let level = Level::from_json(
        r#"{"format":"blockout/1","name":"stage","pieces":[
        {"kind":"block","name":"stage","x":0,"y":-0.2,"z":0,"w":60,"h":0.2,"d":60,"role":"floor"}]}"#,
    )
    .expect("the stage");
    let built = build(&level);
    let ahead = |speed: f32| Motion {
        velocity: Vec3::new(0.0, 0.0, -speed),
        grounded: true,
        ..Default::default()
    };
    let rows: [Motion; 8] = [
        ahead(0.0),
        ahead(1.4),
        ahead(4.5),
        ahead(7.0),
        Motion {
            velocity: Vec3::new(0.0, 0.0, 1.8),
            ..ahead(0.0)
        },
        Motion {
            velocity: Vec3::new(4.5, 0.0, 0.0),
            ..ahead(0.0)
        },
        Motion {
            crouched: true,
            ..ahead(2.0)
        },
        // A jump: see below.
        ahead(4.5),
    ];
    let gpu = gpu::open().expect("a GPU");
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, format);
    renderer.set_scene(
        &gpu.device,
        &gpu.queue,
        &SceneInput {
            level: &level,
            built: &built,
            selected: &[],
            hide_ceilings: false,
            hide_blockers: false,
            pictures: None,
            lines: &[],
            cells: None,
            show_markers: false,
            backdrop: Backdrop::default(),
            realistic: true,
            hide_lifts: false,
            light: None,
        },
    );
    let (w, h) = (1500u32, 215u32);
    let mut picture = Vec::new();
    for (row, motion) in rows.iter().enumerate() {
        let mut body = Mannequin::new(1.8);
        for _ in 0..120 {
            body.update(DT, motion, |_| Some(0.0));
        }
        let mut all = Tris::default();
        let mut m = *motion;
        for column in 0..COLUMNS {
            let shown = Motion {
                feet: Vec3::new(0.0, m.feet.y, -(column as f32 - 4.0) * APART),
                ..m
            };
            // The mannequin knows its height above the ground itself.
            let tris = body.tris(&shown);
            all.append(tris);
            for _ in 0..if row == 7 { 5 } else { 4 } {
                if row == 7 {
                    // Up at 7 m/s, with the default gravity.
                    if column == 0 && m.grounded {
                        m.grounded = false;
                        m.velocity.y = 7.0;
                    }
                    if !m.grounded {
                        m.velocity.y -= 20.0 * DT;
                        m.feet.y += m.velocity.y * DT;
                        if m.feet.y <= 0.0 {
                            m.feet.y = 0.0;
                            m.velocity.y = 0.0;
                            m.grounded = true;
                        }
                    }
                }
                body.update(DT, &m, |_| Some(0.0));
            }
        }
        let seen = all.indices.len() as u32;
        renderer.set_figure(&gpu.device, &gpu.queue, Some((&all, seen)));
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let half = std::f32::consts::FRAC_PI_2;
        let camera = if front {
            // From ahead and to the side.
            Camera {
                eye: Vec3::new(17.0, 5.0, -13.0),
                yaw: -half - 0.65,
                pitch: -0.2,
                fov_y: 0.105,
                ortho: None,
            }
        } else {
            Camera {
                eye: Vec3::new(40.0, 1.6, 0.0),
                yaw: -half,
                pitch: -0.012,
                fov_y: 0.062,
                ortho: None,
            }
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        renderer.render(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &texture.create_view(&Default::default()),
            (w, h),
            [0.0, 0.0, w as f32, h as f32],
            &camera,
        );
        gpu.queue.submit([encoder.finish()]);
        picture
            .extend(readback::read(&gpu.device, &gpu.queue, &texture, (w, h)).expect("a picture"));
    }
    save_png(out.as_ref(), w, h * rows.len() as u32, &picture).expect("saving");
}
