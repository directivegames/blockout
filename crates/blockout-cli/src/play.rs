//! The headless player: real movement physics along a route.

use anyhow::{Context as _, Result};
use blockout_core::level::Level;
use blockout_core::plan::{PlanOptions, plan_png};
use blockout_core::check;
use blockout_sim::{BotOptions, BotResult, play_route};
use glam::Vec3;

/// Runs the headless player along `route`, or along the checks' route from
/// the start to the goal.
pub fn play(level: &Level, route: Option<Vec<[f32; 3]>>, run: bool) -> Result<BotResult> {
    let start = level
        .start()
        .context("the level has no start marker")?;
    let start = Vec3::new(start.x, start.y, start.z);
    let points: Vec<Vec3> = match route {
        Some(r) => r.into_iter().map(Vec3::from).collect(),
        None => {
            let report = check(level);
            let route = report.route.context(
                "the checks found no route from the start to a goal: add a goal marker, or pass --route",
            )?;
            route.points.into_iter().map(Vec3::from).collect()
        }
    };
    Ok(play_route(
        level,
        start,
        &points,
        &BotOptions {
            run,
            ..BotOptions::default()
        },
    ))
}

/// The plan with the headless player's trail drawn on it.
pub fn trail_png(level: &Level, result: &BotResult) -> Result<Vec<u8>> {
    let report = check(level);
    let trails = [result.trail.clone()];
    plan_png(
        level,
        &PlanOptions {
            report: Some(&report),
            trails: &trails,
            ..PlanOptions::default()
        },
    )
}
