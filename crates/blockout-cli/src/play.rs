//! The headless player: real movement physics along a route.

use anyhow::{Context as _, Result};
use blockout_core::check;
use blockout_core::level::Level;
use blockout_core::plan::{PlanOptions, plan_png};
use blockout_sim::{BotOptions, BotResult, play_route};
use glam::Vec3;

/// Runs the headless player along `route`, or along the checks' route from
/// the start to the goal.
pub fn play(level: &Level, route: Option<Vec<[f32; 3]>>, run: bool) -> Result<BotResult> {
    let start = level.start().context("the level has no start marker")?;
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

/// The result as JSON for people and agents: the trail rounded to
/// centimetres and thinned to one point every half metre or so.
pub fn summary(result: &BotResult) -> serde_json::Value {
    let mut trail: Vec<[f32; 3]> = Vec::new();
    for p in &result.trail {
        let keep = trail
            .last()
            .is_none_or(|q| Vec3::from(*q).distance(Vec3::from(*p)) >= 0.5);
        if keep {
            trail.push(*p);
        }
    }
    if let (Some(last), Some(p)) = (trail.last(), result.trail.last())
        && Vec3::from(*last).distance(Vec3::from(*p)) > 0.01
    {
        trail.push(*p);
    }
    let round = |p: [f32; 3]| p.map(|v| (v as f64 * 100.0).round() / 100.0);
    serde_json::json!({
        "message": result.message,
        "complete": result.complete,
        "reached": result.reached,
        "seconds": (result.seconds as f64 * 10.0).round() / 10.0,
        "fell": result.fell,
        "died": result.died,
        "stuck_at": result.stuck_at.map(round),
        "trail": trail.into_iter().map(round).collect::<Vec<_>>(),
    })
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
