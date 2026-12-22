//! The headless player: real movement physics along a route.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result};
use blockout_core::check;
use blockout_core::check::{routes_to, touch};
use blockout_core::floor::Floors;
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
    /// Where it hardly moved for a while.
    held_up: Vec<HeldUp>,
    /// The piece it ran into where it got stuck.
    stuck_by: Option<String>,
}

/// A place where a run lost time.
struct HeldUp {
    at: [f32; 3],
    seconds: f32,
    /// The piece in its way.
    by: Option<String>,
}

/// Hardly moving for longer than this counts as held up, in seconds.
const HELD_UP: f32 = 1.5;
/// ... and moving less than this, in metres.
const HARDLY: f32 = 0.8;

/// The piece that kept the player from moving on the most between two points
/// of its trail.
fn blocker(level: &Level, result: &BotResult, from: usize, to: usize) -> Option<String> {
    let mut count: BTreeMap<usize, usize> = BTreeMap::new();
    for (at, piece) in &result.blocked {
        if (from..=to).contains(at) {
            *count.entry(*piece).or_default() += 1;
        }
    }
    let (piece, _) = count.into_iter().max_by_key(|(_, n)| *n)?;
    Some(level.pieces[piece].name().to_string())
}

/// Where the trail stays in one place for long. Its points are a tenth of a
/// second apart.
fn held_up(level: &Level, result: &BotResult) -> Vec<HeldUp> {
    let trail = &result.trail;
    let mut out = Vec::new();
    let mut i = 0;
    while i < trail.len() {
        let at = Vec3::from(trail[i]);
        let stays = |p: &&[f32; 3]| at.distance(Vec3::from(**p)) < HARDLY;
        let n = trail[i..].iter().take_while(stays).count();
        let seconds = n as f32 / 10.0;
        if seconds < HELD_UP {
            i += 1;
            continue;
        }
        out.push(HeldUp {
            at: trail[i + n - 1],
            seconds,
            by: blocker(level, result, i, i + n),
        });
        i += n;
    }
    out
}

impl Run {
    fn new(level: &Level, result: BotResult, points: &[Vec3], expected: Option<f32>) -> Self {
        let next = points.get(result.reached).map(Vec3::to_array);
        let next = next.filter(|_| !result.complete);
        // What it ran into in the last three seconds.
        let end = result.trail.len();
        let stuck = result.stuck_at.is_some();
        Self {
            held_up: held_up(level, &result),
            stuck_by: stuck
                .then(|| blocker(level, &result, end.saturating_sub(30), end))
                .flatten(),
            result,
            expected,
            next,
        }
    }

    /// Took much longer than the checks expect.
    fn slow(&self) -> bool {
        self.expected
            .is_some_and(|e| self.result.seconds > e * 1.5 + 2.0)
    }

    /// What happened, and where it lost time if it took much longer than it
    /// should.
    fn message(&self) -> String {
        let mut s = self.result.message.clone();
        if let Some(by) = &self.stuck_by {
            s += &format!(" {by} is in its way.");
        }
        if let Some(e) = self.expected
            && self.result.complete
            && self.slow()
        {
            s += &format!(" That is much longer than the {e:.1} s the checks expect.");
            let places: Vec<String> = self.held_up.iter().map(HeldUp::text).collect();
            if !places.is_empty() {
                s += &format!(" It was held up {}.", places.join(", and "));
            }
        }
        s
    }
}

impl HeldUp {
    fn text(&self) -> String {
        let [x, y, z] = self.at;
        let by = self.by.as_ref().map(|b| format!(", with {b} in its way"));
        format!(
            "{:.1} s at ({x:.1}, {y:.1}, {z:.1}){}",
            self.seconds,
            by.unwrap_or_default()
        )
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
    Ok(Run::new(level, result, &points, expected))
}

/// The runs of [`play_to`].
pub struct Runs {
    /// What happened, as JSON.
    pub text: Value,
    /// Every marker was reached.
    pub whole: bool,
    /// The ways of the runs that did not get there, or of all if asked.
    pub trails: Vec<Vec<[f32; 3]>>,
}

/// Runs to each of the markers named (or to all that must be reached), one
/// run each, from `from` or the start marker.
/// With `show` it also gives the way of each run.
pub fn play_to(level: &Level, to: &str, from: Option<&str>, run: bool, show: bool) -> Result<Runs> {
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
                Run::new(level, result, &points, Some(r.seconds))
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
                if show {
                    line["trail"] = json!(thin(&r.result.trail));
                }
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
    let trails = done
        .iter()
        .filter(|d| show || !complete(&d.1))
        .filter_map(|d| Some(d.1.as_ref()?.result.trail.clone()))
        .collect();
    // Of the runs that went well, the time says enough.
    let fine = |d: &(usize, Option<Run>, Value)| !show && d.1.as_ref().is_some_and(Run::fine);
    let (well, rest): (Vec<_>, Vec<_>) = done.into_iter().partition(fine);
    let mut text = json!({
        "reached": reached,
        "of": total,
        "seconds_of_good_runs": well
            .iter()
            .map(|(i, _, line)| (names[*i].to_string(), line["seconds"].clone()))
            .collect::<serde_json::Map<_, _>>(),
        "runs_to_look_at": rest.into_iter().map(|d| d.2).collect::<Vec<_>>(),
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
        text,
        whole: reached == total,
        trails,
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
        "held_up": run.held_up.iter().map(|h| json!({
            "at": round(h.at), "seconds": tenth(h.seconds), "in_its_way": h.by,
        })).collect::<Vec<_>>(),
        "in_its_way": run.stuck_by,
        "tried_again_at": r.retries.iter().copied().map(round).collect::<Vec<_>>(),
        "trail": thin(&r.trail),
    })
}

/// The plans of the floors where runs that failed ended, with their ways on
/// them. The other floors would only be in the way.
pub fn ends_png(level: &Level, trails: &[Vec<[f32; 3]>]) -> Result<Vec<(String, Vec<u8>)>> {
    let floors = Floors::of(level);
    let ends = trails.iter().filter_map(|t| t.last());
    let ends: BTreeSet<usize> = ends.map(|p| floors.at(p[1])).collect();
    ends.into_iter()
        .map(|f| {
            let name = floors.list()[f].name.clone();
            let png = trail_png(level, trails, Some(&name))?;
            Ok((name, png))
        })
        .collect()
}

/// The plan, of one floor or of all, with the trails of the headless player
/// drawn on it.
pub fn trail_png(level: &Level, trails: &[Vec<[f32; 3]>], floor: Option<&str>) -> Result<Vec<u8>> {
    let report = check(level);
    plan_png(
        level,
        &PlanOptions {
            report: Some(&report),
            trails,
            floor,
            ..PlanOptions::default()
        },
    )
}

impl Run {
    /// It got there without losing time on the way.
    pub fn fine(&self) -> bool {
        self.result.complete && !self.slow() && self.result.retries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockout_core::command::{apply_all, parse};
    use blockout_core::level::Preset;

    #[test]
    fn a_run_that_lost_time_says_where_and_beside_what() {
        let mut l = Level::new("t", Preset::Fps);
        let all = r#"[{"op":"add","piece":{"kind":"room","name":"hall","w":12,"d":12}},
            {"op":"add","piece":{"kind":"block","name":"rail","x":0,"w":0.3,"d":8,"h":2}}]"#;
        apply_all(&mut l, &parse(all).unwrap()).unwrap();
        // To the rail, two seconds there, and on.
        let walk = (0..10).map(|i| [-4.0 + 0.35 * i as f32, 0.0, 0.0]);
        let wait = (0..20).map(|_| [-0.55, 0.0, 0.0]);
        let on = (0..10).map(|i| [1.0 + 0.4 * i as f32, 0.0, 0.0]);
        let trail: Vec<[f32; 3]> = walk.chain(wait).chain(on).collect();
        let result = BotResult {
            reached: 1,
            complete: true,
            seconds: 4.0,
            trail,
            stuck_at: None,
            fell: false,
            died: false,
            retries: Vec::new(),
            blocked: (12..28).map(|i| (i, 1)).chain([(5, 0)]).collect(),
            message: "Reached all 1 points in 4.0 s.".into(),
        };
        let run = Run::new(&l, result, &[Vec3::X], Some(1.0));
        assert!(!run.fine());
        let said = run.message();
        assert!(said.contains("with rail in its way"), "{said}");
        assert_eq!(run.held_up.len(), 1);
        assert!((run.held_up[0].seconds - 2.1).abs() < 0.3, "{said}");
    }

    #[test]
    fn a_run_that_got_stuck_names_the_piece() {
        let mut l = Level::new("t", Preset::Fps);
        let all = r#"[{"op":"add","piece":{"kind":"room","name":"hall","w":12,"d":12}},
            {"op":"add","piece":{"kind":"marker","name":"start","x":-4}},
            {"op":"add","piece":{"kind":"block","name":"gate","x":0,"w":0.3,"d":12,"h":3}}]"#;
        apply_all(&mut l, &parse(all).unwrap()).unwrap();
        let run = play(&l, Some(vec![[4.0, 0.0, 0.0]]), None, true).unwrap();
        assert!(!run.result.complete);
        assert!(
            run.message().contains("gate is in its way"),
            "{}",
            run.message()
        );
        // Not a post that only stands near.
        let post = r#"{"op":"add","piece":{"kind":"pillar","name":"post","x":-0.9,"z":0.75,"radius":0.2,"h":3}}"#;
        apply_all(&mut l, &parse(post).unwrap()).unwrap();
        let run = play(&l, Some(vec![[4.0, 0.0, 0.0]]), None, true).unwrap();
        assert!(
            run.message().contains("gate is in its way"),
            "{}",
            run.message()
        );
    }
}
