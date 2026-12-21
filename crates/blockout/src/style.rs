//! Colours shared by the panels and the plan view.

use egui::Color32;

pub const PLAN_BG: Color32 = Color32::from_rgb(236, 238, 242);
pub const ROUTE: Color32 = Color32::from_rgb(0, 150, 220);
pub const TRAIL: Color32 = Color32::from_rgb(215, 30, 190);
pub const SELECT: Color32 = Color32::from_rgb(30, 110, 255);
pub const ERROR: Color32 = Color32::from_rgb(215, 45, 40);
pub const WARNING: Color32 = Color32::from_rgb(225, 140, 0);
pub const INFO: Color32 = Color32::from_rgb(100, 110, 130);
pub const MUTED: Color32 = Color32::from_rgb(110, 115, 125);
pub const GOOD: Color32 = Color32::from_rgb(30, 150, 70);

/// Light visuals with a little more room, to match the light 3D view.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Light);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 5.0);
        s.spacing.button_padding = egui::vec2(7.0, 3.0);
    });
}
