//! The headless player: real movement physics along a route.

use anyhow::{Context as _, Result};
use blockout_core::check;
use blockout_core::check::{routes_to, touch};
use blockout_core::level::{Level, MarkerType};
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

/// Runs from the start to each of the markers named (or to all that must be
/// reached), one run each. Says which were reached, as JSON text, and
/// whether all were.
pub fn play_to(level: &Level, to: &str, run: bool) -> Result<(String, bool)> {
    let start = level.start().context("the level has no start marker")?;
    let start = Vec3::new(start.x, start.y, start.z);
    let names: Vec<&str> = if to == "all" {
        level
            .markers()
            .filter(|m| m.marker.must_reach())
            .map(|m| m.name.as_str())
            .collect()
    } else {
        to.split(',').map(str::trim).collect()
    };
    if let Some(n) = names
        .iter()
        .find(|n| !level.markers().any(|m| m.name == **n))
    {
        anyhow::bail!("no marker is named {n:?}");
    }
    let routes = routes_to(level, &names);
    let opts = BotOptions {
        run,
        ..BotOptions::default()
    };
    // Each run is on its own, so they are shared out between threads.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let work = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(name) = names.get(i) else {
                return done;
            };
            let run = routes[i].as_ref().map(|r| {
                let points: Vec<Vec3> = r.points.iter().map(|p| Vec3::from(*p)).collect();
                // Pickups are taken by touching them.
                let take = level
                    .markers()
                    .find(|m| m.name == **name && m.marker == MarkerType::Pickup)
                    .map(|m| touch(&level.player, m))
                    .map(|b| [b.min.to_array(), b.max.to_array()]);
                play_route(level, start, &points, &BotOptions { take, ..opts })
            });
            let line = match &run {
                None => {
                    serde_json::json!({ "marker": name, "complete": false, "message": "The checks found no way there." })
                }
                Some(r) => {
                    serde_json::json!({ "marker": name, "complete": r.complete, "message": r.message })
                }
            };
            done.push((i, run.is_some_and(|r| r.complete), line));
        }
    };
    let mut done = std::thread::scope(|s| {
        let others: Vec<_> = (1..threads.min(names.len()))
            .map(|_| s.spawn(work))
            .collect();
        let mut done = work();
        for t in others {
            done.extend(t.join().expect("a run does not panic"));
        }
        done
    });
    done.sort_by_key(|d| d.0);
    let reached = done.iter().filter(|d| d.1).count();
    let total = done.len();
    let text = serde_json::json!({
        "reached": reached,
        "of": total,
        "runs": done.into_iter().map(|d| d.2).collect::<Vec<_>>(),
    });
    Ok((serde_json::to_string_pretty(&text)?, reached == total))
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
