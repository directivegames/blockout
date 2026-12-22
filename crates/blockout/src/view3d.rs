//! The 3D view's mouse and keys while editing: orbit, pan, zoom, fly,
//! pick, draw a box around pieces, and drag them or their handles.

use blockout_core::geom::piece_bounds;
use blockout_core::level::Piece;
use blockout_render::Camera;
use egui::{PointerButton, Pos2, Rect, Sense};
use glam::Vec3;

use crate::editor::{Editor, Orbit, Tool};
use crate::gizmo::{self, Grab, Lens};
use crate::style;

/// A drag in the 3D view.
#[derive(Debug, Clone)]
pub enum Drag3 {
    Orbit,
    Pan,
    /// Flying with the right button held: WASD moves, the mouse looks.
    Look,
    /// Alt and the right button: nearer and further away.
    Zoom,
    /// Moving, turning or scaling the selection.
    Grab(Grab),
    /// A box around pieces, from here.
    Box(Pos2),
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

pub fn interact(ui: &mut egui::Ui, rect: Rect, ed: &mut Editor) {
    let resp = ui.interact(rect, egui::Id::unique("view3d"), Sense::click_and_drag());
    let lens = Lens::Eye {
        cam: camera(&ed.orbit),
        rect,
    };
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
            } else if pointer.secondary_down() && alt {
                Drag3::Zoom
            } else if pointer.secondary_down() {
                Drag3::Look
            } else if alt || !ed.tool.is_hand() {
                Drag3::Orbit
            } else {
                match grab(ed, &lens, start, shift) {
                    Some(grab) => Drag3::Grab(grab),
                    None => Drag3::Box(start),
                }
            },
        );
    }

    let delta = pointer.delta();
    match ed.drag3.clone() {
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
        Some(Drag3::Zoom) => {
            let k = ((delta.y - delta.x) * 0.006).exp();
            ed.orbit.distance = (ed.orbit.distance * k).clamp(0.5, 2000.0);
        }
        Some(Drag3::Grab(grab)) => {
            if let Some(p) = pointer.latest_pos() {
                let to_corner = ui.input(|i| i.key_down(egui::Key::V));
                gizmo::drag(ed, &lens, &grab, p, to_corner);
            }
        }
        Some(Drag3::Box(_)) | None => {}
    }
    if ed.drag3.is_some() && !pointer.any_down() {
        match (ed.drag3.take(), pointer.latest_pos()) {
            (Some(Drag3::Grab(_)), _) => ed.end_drag(),
            (Some(Drag3::Box(from)), Some(to)) => {
                let r = Rect::from_two_pos(from, to);
                if !gizmo::box_corners(ed, &lens, r, shift) {
                    let names = gizmo::in_box(ed, &lens, r);
                    ed.select_box(names, shift);
                }
            }
            _ => {}
        }
    }

    if resp.clicked_by(PointerButton::Primary)
        && let Some(p) = resp.interact_pointer_pos()
        && !gizmo::click_corner(ed, &lens, p, shift)
        && gizmo::hit(ed, &lens, p).is_none()
    {
        if ed.tool.is_hand() {
            let (o, d) = lens.ray(p);
            let hit = ed.piece_at_ray(o, d);
            ed.click(hit.as_deref(), shift);
        } else {
            ed.say("Place new pieces in the plan view.");
        }
    }

    let look = style::look(ui.ctx());
    let painter = ui.painter_at(rect);
    let held = match &ed.drag3 {
        Some(Drag3::Grab(grab)) => Some(grab),
        _ => None,
    };
    let mouse = pointer.latest_pos();
    gizmo::paint(
        &painter,
        ed,
        &lens,
        held,
        resp.hover_pos().or(held.and(mouse)),
    );
    if held.is_some() {
        gizmo::paint_words(&painter, ed, mouse, &look);
    }
    if let (Some(Drag3::Box(from)), Some(to)) = (&ed.drag3, mouse) {
        gizmo::paint_box(&painter, *from, to, &look);
    }
}

/// Takes hold of the handle or the piece at `p`, if a drag there moves
/// something.
fn grab(ed: &mut Editor, lens: &Lens, p: Pos2, shift: bool) -> Option<Grab> {
    if let Some(handle) = gizmo::hit(ed, lens, p) {
        return gizmo::grab(ed, lens, handle, p, shift);
    }
    if ed.tool != Tool::Move {
        return None;
    }
    let (o, d) = lens.ray(p);
    let hit = ed.piece_at_ray(o, d)?;
    if !ed.selection.contains(&hit) {
        // The floor of a room is where a box around things in it begins.
        if matches!(ed.level.get(&hit), Some(Piece::Room(_))) {
            return None;
        }
        ed.select(Some(&hit), shift);
    }
    let piece = ed.level.get(&hit)?;
    let height = piece_bounds(&ed.level, piece)?.min.y;
    gizmo::grab_pieces(ed, lens, height, p, shift)
}

/// Frames `b` (or the whole level) in the 3D view, keeping the angle.
pub fn frame(ed: &mut Editor) {
    if let Some(b) = ed.focus_box() {
        let size = b.size().length().max(3.0);
        ed.orbit.target = b.center();
        ed.orbit.distance = size * 1.1;
    }
}
