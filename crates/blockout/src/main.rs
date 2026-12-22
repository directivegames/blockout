//! Blockout: build game levels from simple shapes and test them by playing
//! them, by hand or through AI agents.

// A release build is a GUI program: no console window on Windows. Output
// still reaches a pipe or file the caller redirects, as for `--version`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod editor;
mod frame;
mod gizmo;
mod icons;
mod lamps;
mod menu_keys;
mod minimap;
mod perf;
mod plan_view;
mod play;
mod shelf;
mod side_view;
mod style;
#[cfg(test)]
mod tests;
mod tool_icons;
mod tree;
mod ui;
mod view3d;

use std::path::PathBuf;

use anyhow::{Context as _, Result, anyhow, bail};
use dg_ui::egui_theme;

/// Blockout as the updater knows it (`app-spec.rs`, shared with `cargo
/// xtask dist`).
pub const SPEC: dg_update::AppSpec = include!("../../../app-spec.rs");

const USAGE: &str = "Usage: blockout [level.blockout.json] [options]

Opens Blockout, with the level if one is given (a new one is made at that
path if the file does not exist). The window reloads the file when another
program, such as blockout-cli or an AI agent, changes it.

  --screenshot <out.png>   draw the window into an image and exit
      --size WxH             its size (default 1600x1000)
      --layout split|3d|plan which views to show
      --select <name>        select a piece first
      --tool <name>          take a tool in hand first, such as move or rotate
      --floor <name>|all     the floor to show (default: the start marker's)
      --play                 show play mode, from the start marker
      --third-person         show play mode from behind the player
      --flat                 show play mode without the realistic light
      --no-materials         show the plain colours of roles
      --theme <name>         its theme, such as \"GitHub Dark\" (default GitHub Light)
  -V, --version            print the version
  --update                 install the latest release, if newer, and exit
  -h, --help               print this help

BLOCKOUT_HOME names the folder for settings instead of the default.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a.starts_with('-')) {
        attach_console();
    }
    if let Err(err) = run(args) {
        eprintln!("blockout: {err:#}");
        std::process::exit(1);
    }
}

fn run(args: Vec<String>) -> Result<()> {
    let mut file: Option<PathBuf> = None;
    let mut shot = Shot::default();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("{a} needs a value"));
        match a.as_str() {
            "-V" | "--version" => {
                println!("blockout {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--update" => {
                return dg_update::update_cli(&SPEC).map_err(|e| anyhow!("{e}"));
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--screenshot" => shot.out = Some(PathBuf::from(value()?)),
            "--size" => {
                let v = value()?;
                let (w, h) = v
                    .split_once('x')
                    .context("--size takes WxH, such as 1600x1000")?;
                shot.size = (w.parse()?, h.parse()?);
            }
            "--layout" => {
                shot.layout = Some(match value()?.as_str() {
                    "split" => editor::Layout::Split,
                    "3d" => editor::Layout::ThreeD,
                    "plan" => editor::Layout::Plan,
                    other => bail!("unknown layout {other:?}: use split, 3d or plan"),
                })
            }
            "--select" => shot.select.push(value()?),
            "--tool" => {
                let name = value()?;
                let named = |t: &editor::Tool| t.label().eq_ignore_ascii_case(&name);
                let tool = shelf::tools().find(named);
                shot.tool = Some(tool.with_context(|| {
                    let names: Vec<&str> = shelf::tools().map(|t| t.label()).collect();
                    format!(
                        "no tool is called {name:?}: use one of {}",
                        names.join(", ")
                    )
                })?);
            }
            "--floor" => shot.floor = Some(value()?),
            "--play" => shot.play = true,
            "--flat" => (shot.play, shot.flat) = (true, true),
            "--no-materials" => shot.no_materials = true,
            "--third-person" => (shot.play, shot.third_person) = (true, true),
            "--theme" => {
                let name = value()?;
                shot.theme = Some(egui_theme::find(&name).with_context(|| {
                    let names: Vec<&str> = egui_theme::all().iter().map(|t| &*t.name).collect();
                    format!(
                        "no theme is called {name:?}: use one of {}",
                        names.join(", ")
                    )
                })?);
            }
            other if other.starts_with('-') => bail!("unknown option {other}\n\n{USAGE}"),
            path => file = Some(PathBuf::from(path)),
        }
    }
    match shot.out.clone() {
        Some(out) => screenshot(file, &shot, &out),
        None => app::run(file),
    }
}

#[derive(Default)]
struct Shot {
    out: Option<PathBuf>,
    size: (u32, u32),
    layout: Option<editor::Layout>,
    select: Vec<String>,
    tool: Option<editor::Tool>,
    floor: Option<String>,
    play: bool,
    third_person: bool,
    flat: bool,
    no_materials: bool,
    theme: Option<&'static egui_theme::Theme>,
}

/// Draws the window's contents into an image, without a window: for
/// checking the app from scripts and by AI agents.
fn screenshot(file: Option<PathBuf>, shot: &Shot, out: &std::path::Path) -> Result<()> {
    let mut ed = match &file {
        Some(p) => editor::Editor::open(p)?,
        None => editor::Editor::new(editor::Editor::starter(), None),
    };
    if let Some(l) = shot.layout {
        ed.layout = l;
    }
    for name in &shot.select {
        if ed.level.find(name).is_none() {
            bail!("no piece is named {name:?}");
        }
        ed.select(Some(name), true);
    }
    if let Some(tool) = shot.tool {
        ed.pick(tool);
    }
    match shot.floor.as_deref() {
        Some("all") => ed.show_floor(None),
        Some(name) => {
            let floor = ed.floors.find(name);
            if floor.is_none() {
                bail!("no floor is named {name:?}");
            }
            ed.show_floor(floor);
        }
        None => {}
    }
    let (w, h) = if shot.size.0 == 0 {
        (1600, 1000)
    } else {
        shot.size
    };
    let gpu = blockout_render::gpu::open().map_err(|e| anyhow!(e))?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screenshot"),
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
    let view = texture.create_view(&Default::default());
    let mut frame = frame::Frame::new(&gpu.device, &gpu.queue, format, ed, None);
    // Its numbers would make every image different.
    frame.s.settings.show_fps = false;
    frame.s.settings.realistic = !shot.flat;
    frame.s.settings.materials = !shot.no_materials;
    if let Some(theme) = shot.theme {
        let themes = egui_theme::Themes::default().picking(&theme.name, theme.dark);
        egui_theme::apply(&themes, &frame.ctx);
    }
    if shot.play {
        frame.start_play(false);
        if let Some(play) = &mut frame.s.play {
            play.third_person = shot.third_person;
        }
    }
    // A few frames, so the layout settles and play mode lands on the floor.
    let frames = if shot.play { 40 } else { 4 };
    for i in 0..frames {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w as f32, h as f32),
            )),
            predicted_dt: 1.0 / 60.0,
            max_texture_side: Some(gpu.device.limits().max_texture_dimension_2d as usize),
            ..Default::default()
        };
        frame.draw(&gpu.device, &gpu.queue, &view, (w, h), raw);
        if i == 0 {
            frame.finish_light();
        }
    }
    let rgba = blockout_render::readback::read(&gpu.device, &gpu.queue, &texture, (w, h))
        .map_err(|e| anyhow!(e))?;
    blockout_render::save_png(out, w, h, &rgba).map_err(|e| anyhow!(e))?;
    println!("Wrote {}.", out.display());
    Ok(())
}

/// Attaches to the console of the terminal that started the app, so a
/// release build prints `--version` and `--help` there.
fn attach_console() {
    #[cfg(all(windows, not(debug_assertions)))]
    {
        unsafe extern "system" {
            fn GetStdHandle(which: u32) -> isize;
            fn AttachConsole(process: u32) -> i32;
        }
        const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        // SAFETY: plain Win32 calls with constant arguments.
        unsafe {
            let handle = GetStdHandle(STD_OUTPUT_HANDLE);
            if handle == 0 || handle == -1 {
                AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}
