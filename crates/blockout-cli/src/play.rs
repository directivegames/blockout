//! The headless player: real movement physics along a route.

use anyhow::{Context as _, Result};
use blockout_core::check;
use blockout_core::check::{routes_to, touch};
use blockout_core::level::{Level, MarkerType};
use blockout_core::plan::{PlanOptions, plan_png};
use blockout_sim::{BotOptions, BotResult, play_route};
use glam::Vec3;
use serde_json::{Value, json};

/// One run, and what the checks expected of it.
pub struct Run {
    pub result: BotResult,
    /// How long the checks say the way takes, at walking speed.
    pub expected: Option<f32>,
    /// The point it was on its way to when it stopped.
    next: Option<[f32; 3]>,
}

impl Run {
    fn new(result: BotResult, points: &[Vec3], expected: Option<f32>) -> Self {
        let next = points.get(result.reached).map(Vec3::to_array);
        let next = next.filter(|_| !result.complete);
        Self {
            result,
            expected,
            next,
        }
    }

    /// What happened, and a word when it took much longer than it should.
    fn message(&self) -> String {
        let mut s = self.result.message.clone();
        if let Some(e) = self.expected
            && self.result.complete
            && self.result.seconds > e * 1.5 + 2.0
        {
            s += &format!(
                " That is much longer than the {e:.1} s the checks expect: see in the trail \
                 where it was held up."
            );
        }
        s
    }
}

/// Where a run starts: at `from`, a marker or a point, or at the start
/// marker.
fn whence(level: &Level, from: Option<&str>) -> Result<Vec3> {
    let Some(from) = from else {
        let m = level.start().context("the level has no start marker")?;
        return Ok(Vec3::new(m.x, m.y, m.z));
    };
    if let Some(m) = level.markers().find(|m| m.name == from) {
        return Ok(Vec3::new(m.x, m.y, m.z));
    }
    let parts: Vec<f32> = from
        .split(',')
        .filter_map(|v| v.trim().parse().ok())
        .collect();
    match parts[..] {
        [x, y, z] => Ok(Vec3::new(x, y, z)),
        _ => anyhow::bail!("from is {from:?}, which is no marker and no point \"x,y,z\""),
    }
}

/// Runs the headless player along `route`, or along the checks' route to
/// the goal. It starts at `from`, or at the start marker.
pub fn play(
    level: &Level,
    route: Option<Vec<[f32; 3]>>,
    from: Option<&str>,
    run: bool,
) -> Result<Run> {
    let start = whence(level, from)?;
    let (points, expected) = match route {
        Some(r) => (r, None),
        None => {
            let goals: Vec<&str> = level
                .markers()
                .filter(|m| m.marker == MarkerType::Goal)
                .map(|m| m.name.as_str())
                .collect();
            let found = routes_to(level, start, &goals)?
                .into_iter()
                .flatten()
                .next();
            let r = found.context(
                "the checks found no route to a goal: see what blockout check says, add a goal \
                 marker, or give the points to go through (route)",
            )?;
            (r.points, Some(r.seconds))
        }
    };
    let points: Vec<Vec3> = points.into_iter().map(Vec3::from).collect();
    let opts = BotOptions {
        run,
        ..BotOptions::default()
    };
    let result = play_route(level, start, &points, &opts);
    Ok(Run::new(result, &points, expected))
}

/// The runs of [`play_to`].
pub struct Runs {
    /// What happened, as JSON text.
    pub text: String,
    /// Every marker was reached.
    pub whole: bool,
    /// The ways of the runs that did not get there.
    pub failed: Vec<Vec<[f32; 3]>>,
}

/// Runs to each of the markers named (or to all that must be reached), one
/// run each, from `from` or the start marker.
pub fn play_to(level: &Level, to: &str, from: Option<&str>, run: bool) -> Result<Runs> {
    let start = whence(level, from)?;
    let all = to == "all";
    let names: Vec<&str> = if all {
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
    let routes = routes_to(level, start, &names)?;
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
                let result = play_route(level, start, &points, &BotOptions { take, ..opts });
                Run::new(result, &points, Some(r.seconds))
            });
            let mut line = json!({
                "marker": name,
                "complete": run.as_ref().is_some_and(|r| r.result.complete),
                "message": run.as_ref().map_or(
                    "The checks found no way there: see what blockout check says.".into(),
                    Run::message,
                ),
            });
            if let Some(r) = &run {
                line["seconds"] = tenth(r.result.seconds);
                if !r.result.complete {
                    // Its last few metres.
                    let trail = thin(&r.result.trail);
                    line["last_points"] = json!(trail[trail.len().saturating_sub(6)..]);
                    line["on_the_way_to"] = json!(r.next.map(round));
                }
            }
            done.push((i, run, line));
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
    let complete = |r: &Option<Run>| r.as_ref().is_some_and(|r| r.result.complete);
    let reached = done.iter().filter(|d| complete(&d.1)).count();
    let total = done.len();
    let failed = done
        .iter()
        .filter(|d| !complete(&d.1))
        .filter_map(|d| Some(d.1.as_ref()?.result.trail.clone()))
        .collect();
    let mut text = json!({
        "reached": reached,
        "of": total,
        "runs": done.into_iter().map(|d| d.2).collect::<Vec<_>>(),
    });
    let enemies: Vec<&str> = level
        .markers()
        .filter(|m| m.marker == MarkerType::Enemy)
        .map(|m| m.name.as_str())
        .collect();
    if all && !enemies.is_empty() {
        text["not_tried"] = json!({
            "enemies": enemies,
            "why": "All is what the player must reach. To try enemies, name them.",
        });
    }
    Ok(Runs {
        text: serde_json::to_string_pretty(&text)?,
        whole: reached == total,
        failed,
    })
}

/// Rounded to centimetres.
fn round(p: [f32; 3]) -> [f64; 3] {
    p.map(|v| (v as f64 * 100.0).round() / 100.0)
}

fn tenth(seconds: f32) -> Value {
    json!((seconds as f64 * 10.0).round() / 10.0)
}

/// One point every half metre or so, and the last.
fn thin(trail: &[[f32; 3]]) -> Vec<[f64; 3]> {
    let mut out: Vec<[f32; 3]> = Vec::new();
    let far = |a: &[f32; 3], b: &[f32; 3]| Vec3::from(*a).distance(Vec3::from(*b));
    for p in trail {
        if out.last().is_none_or(|q| far(q, p) >= 0.5) {
            out.push(*p);
        }
    }
    if let (Some(last), Some(p)) = (out.last(), trail.last())
        && far(last, p) > 0.01
    {
        out.push(*p);
    }
    out.into_iter().map(round).collect()
}

/// The result as JSON for people and agents.
pub fn summary(run: &Run) -> Value {
    let r = &run.result;
    json!({
        "message": run.message(),
        "complete": r.complete,
        "reached": r.reached,
        "seconds": tenth(r.seconds),
        "expected_seconds": run.expected.map(tenth),
        "fell": r.fell,
        "died": r.died,
        "stuck_at": r.stuck_at.map(round),
        "on_the_way_to": run.next.map(round),
        "tried_again_at": r.retries.iter().copied().map(round).collect::<Vec<_>>(),
        "trail": thin(&r.trail),
    })
}

/// The plan with the trails of the headless player drawn on it.
pub fn trail_png(level: &Level, trails: &[Vec<[f32; 3]>]) -> Result<Vec<u8>> {
    let report = check(level);
    plan_png(
        level,
        &PlanOptions {
            report: Some(&report),
            trails,
            ..PlanOptions::default()
        },
    )
}
