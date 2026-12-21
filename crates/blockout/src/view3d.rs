//! The 3D view's mouse and keys while editing: orbit, pan, zoom, fly,
//! pick, and drag pieces across the floor.

use blockout_core::command::Command;
use blockout_core::geom::piece_bounds;
use blockout_core::level::snap;
use blockout_render::Camera;
use egui::{PointerButton, Rect, Sense};
use glam::{Vec2, Vec3};

use crate::editor::{Editor, Orbit, Tool};

/// A drag in the 3D view.
#[derive(Debug, Clone, Copy)]
pub enum Drag3 {
    Orbit,
    Pan,
    /// Flying with the right button held: WASD moves, the mouse looks.
    Look,
    /// Moving the selection across the plane at `height`, from `start`.
    Move {
        start: Vec3,
        height: f32,
    },
}

pub fn camera(orbit: &Orbit) -> Camera {
    Camera {
        eye: orbit.eye(),
        yaw: orbit.yaw,
        pitch: orbit.pitch,
        fov_y: 60f32.to_radians(),
        ortho: None,
    }
}

fn ndc(rect: Rect, p: egui::Pos2) -> Vec2 {
    Vec2::new(
        (p.x - rect.left()) / rect.width() * 2.0 - 1.0,
        1.0 - (p.y - rect.top()) / rect.height() * 2.0,
    )
}

/// Where the ray through `p` meets the level plane at `height`.
fn on_plane(cam: &Camera, rect: Rect, p: egui::Pos2, height: f32) -> Option<Vec3> {
    let (o, d) = cam.ray(ndc(rect, p), rect.aspect_ratio());
    if d.y.abs() < 1e-4 {
        return None;
    }
    let t = (height - o.y) / d.y;
    (t > 0.0).then(|| o + d * t)
}

pub fn interact(ui: &mut egui::Ui, rect: Rect, ed: &mut Editor) {
    let resp = ui.interact(rect, egui::Id::unique("view3d"), Sense::click_and_drag());
    let cam = camera(&ed.orbit);
    let (pointer, shift, alt, dt) = ui.input(|i| {
        (
            i.pointer.clone(),
            i.modifiers.shift,
            i.modifiers.alt,
            i.stable_dt.min(0.1),
        )
    });

    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            ed.orbit.distance = (ed.orbit.distance * (-scroll * 0.002).exp()).clamp(0.5, 2000.0);
        }
    }

    if resp.drag_started() {
        let start = pointer.press_origin().unwrap_or_default();
        ed.drag3 = Some(
            if pointer.button_down(PointerButton::Middle) || (pointer.secondary_down() && shift) {
                Drag3::Pan
            } else if pointer.secondary_down() {
                Drag3::Look
            } else if alt || ed.tool != Tool::Select {
                Drag3::Orbit
            } else {
                let (o, d) = cam.ray(ndc(rect, start), rect.aspect_ratio());
                match ed.piece_at_ray(o, d) {
                    Some(hit) => {
                        if !ed.selection.contains(&hit) {
                            ed.select(Some(&hit), shift);
                        }
                        let height = ed
                            .level
                            .get(&hit)
                            .and_then(|p| piece_bounds(&ed.level, p))
                            .map_or(0.0, |b| b.min.y);
                        match on_plane(&cam, rect, start, height) {
                            Some(start) => {
                                let label = format!("Move {}", ed.selection.join(", "));
                                ed.begin_drag(&label);
                                Drag3::Move { start, height }
                            }
                            None => Drag3::Orbit,
                        }
                    }
                    None => Drag3::Orbit,
                }
            },
        );
    }

    let delta = pointer.delta();
    match ed.drag3 {
        Some(Drag3::Orbit) => {
            ed.orbit.yaw += delta.x * 0.008;
            ed.orbit.pitch = (ed.orbit.pitch - delta.y * 0.008).clamp(-1.55, 1.2);
        }
        Some(Drag3::Look) => {
            // Turn about the eye, not the target.
            let eye = ed.orbit.eye();
            ed.orbit.yaw += delta.x * 0.005;
            ed.orbit.pitch = (ed.orbit.pitch - delta.y * 0.005).clamp(-1.55, 1.55);
            ed.orbit.target = eye + ed.orbit.forward() * ed.orbit.distance;
            // WASD, Q and E fly while the button is held.
            let (f, r, u, fast) = ui.input(|i| {
                let k = |a: egui::Key, b: egui::Key| {
                    (i.key_down(a) as i32 - i.key_down(b) as i32) as f32
                };
                (
                    k(egui::Key::W, egui::Key::S),
                    k(egui::Key::D, egui::Key::A),
                    k(egui::Key::E, egui::Key::Q),
                    i.modifiers.shift,
                )
            });
            let speed = if fast { 24.0 } else { 8.0 } * dt;
            let fwd = ed.orbit.forward();
            let right = Vec3::new(ed.orbit.yaw.cos(), 0.0, ed.orbit.yaw.sin());
            ed.orbit.target += (fwd * f + right * r + Vec3::Y * u) * speed;
            if f != 0.0 || r != 0.0 || u != 0.0 {
                ui.ctx().request_repaint();
            }
        }
        Some(Drag3::Pan) => {
            let k = ed.orbit.distance * 0.0016;
            let right = Vec3::new(ed.orbit.yaw.cos(), 0.0, ed.orbit.yaw.sin());
            let up = right.cross(ed.orbit.forward()).normalize_or_zero();
            ed.orbit.target += (-right * delta.x + up * delta.y) * k;
        }
        Some(Drag3::Move { start, height }) => {
            if let Some(p) = pointer.latest_pos()
                && let Some(now) = on_plane(&cam, rect, p, height)
            {
                let g = ed.level.grid;
                let d = now - start;
                let by = [snap(d.x, g), 0.0, snap(d.z, g)];
                let names = ed.selection.clone();
                ed.drag_to(&[Command::Move { names, by }]);
            }
        }
        None => {}
    }
    if ed.drag3.is_some() && !pointer.any_down() {
        if let Some(Drag3::Move { .. }) = ed.drag3 {
            ed.end_drag();
        }
        ed.drag3 = None;
    }

    if resp.clicked_by(PointerButton::Primary)
        && let Some(p) = resp.interact_pointer_pos()
    {
        let (o, d) = cam.ray(ndc(rect, p), rect.aspect_ratio());
        match ed.tool {
            Tool::Select => {
                let hit = ed.piece_at_ray(o, d);
                ed.select(hit.as_deref(), shift);
            }
            _ => ed.say("Place new pieces in the plan view."),
        }
    }
}

/// Frames `b` (or the whole level) in the 3D view, keeping the angle.
pub fn frame(ed: &mut Editor) {
    if let Some(b) = ed.focus_box() {
        let size = b.size().length().max(3.0);
        ed.orbit.target = b.center();
        ed.orbit.distance = size * 1.1;
    }
}
