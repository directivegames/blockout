//! The app's look: the theme's colours, and the few the panels and the plan
//! view add to them.

use blockout_core::level::MarkerType;
use dg_ui::egui_theme::{self, mix};
use egui::Color32;

/// Marks on the plan view, the same in every theme.
pub const ROUTE: Color32 = Color32::from_rgb(0, 150, 220);
pub const TRAIL: Color32 = Color32::from_rgb(215, 30, 190);
pub const ERROR_MARK: Color32 = Color32::from_rgb(215, 45, 40);
pub const WARNING_MARK: Color32 = Color32::from_rgb(225, 140, 0);
pub const INFO_MARK: Color32 = Color32::from_rgb(100, 110, 130);

/// The colours for the theme on screen.
#[derive(Clone, Copy)]
pub struct Look {
    pub dark: bool,
    pub text: Color32,
    pub muted: Color32,
    pub border: Color32,
    /// Behind the menu and the tools.
    pub title_bar: Color32,
    pub status_bar: Color32,
    /// Text about problems, and about their absence.
    pub error: Color32,
    pub warning: Color32,
    pub info: Color32,
    pub good: Color32,
    /// What is selected in the plan view.
    pub select: Color32,
    pub plan: Color32,
    pub plan_minor: Color32,
    pub plan_major: Color32,
    /// Behind text on the views.
    pub label: Color32,
    /// Behind the level in the 3D view, and the ground under it.
    pub sky: Color32,
    pub ground: Color32,
}

/// The look of the theme on screen now.
pub fn look(ctx: &egui::Context) -> Look {
    let theme = egui_theme::current(ctx);
    let c = &theme.colors;
    let over = |amount| mix(c.background, c.text, amount);
    let (plan, sky) = if theme.dark {
        (over(0.04), over(0.08))
    } else {
        (over(0.07), over(0.13))
    };
    Look {
        dark: theme.dark,
        text: c.text,
        muted: c.muted,
        border: c.border,
        title_bar: c.title_bar,
        status_bar: c.status_bar,
        error: c.error,
        // The light themes' own is nearly black in some.
        warning: if theme.dark {
            c.warning
        } else {
            Color32::from_rgb(176, 96, 0)
        },
        info: c.info,
        good: c.success,
        select: if theme.dark {
            Color32::from_rgb(80, 160, 255)
        } else {
            Color32::from_rgb(30, 110, 255)
        },
        plan,
        plan_minor: mix(plan, c.text, 0.06),
        plan_major: mix(plan, c.text, 0.15),
        label: c.background.gamma_multiply(0.85),
        sky,
        ground: if theme.dark {
            mix(sky, c.text, 0.16)
        } else {
            mix(sky, c.text, 0.09)
        },
    }
}

pub fn rgb(c: [f32; 3]) -> Color32 {
    let [r, g, b] = c.map(|v| (v * 255.0) as u8);
    Color32::from_rgb(r, g, b)
}

/// The marker's colour as text: darker on a light theme, lighter on a dark
/// one.
pub fn marker_color(m: MarkerType, dark: bool) -> Color32 {
    let to = |v: f32| if dark { 90.0 + v * 165.0 } else { v * 200.0 };
    let [r, g, b] = m.color().map(|v| to(v) as u8);
    Color32::from_rgb(r, g, b)
}

/// A little more room between things than egui gives.
pub fn apply(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 5.0);
        s.spacing.button_padding = egui::vec2(7.0, 3.0);
    });
}
