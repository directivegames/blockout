//! How fast the window draws: the time of each recent frame, and the small
//! display of it over the views.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use egui::{Color32, FontId, Rect, pos2, vec2};

use crate::style::{self, Look};

/// The graph shows this many frames: three seconds at 60 a second.
const FRAMES: usize = 180;
/// The numbers change this often, so they can be read.
const REFRESH: Duration = Duration::from_millis(250);

/// One frame's times, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    /// Since the frame before it.
    gap: f32,
    /// The part of that the app spent working.
    work: f32,
}

/// What the display says.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Numbers {
    pub fps: f32,
    /// The average work for a frame, in milliseconds.
    pub work: f32,
    /// The longest time between two frames in the graph, in milliseconds.
    pub slowest: f32,
}

#[derive(Default)]
pub struct Perf {
    samples: VecDeque<Sample>,
    began: Option<Instant>,
    /// The time from the frame before this one to this one.
    gap: Option<Duration>,
    shown: Numbers,
    shown_at: Option<Instant>,
}

impl Perf {
    /// A frame starts.
    pub fn begin(&mut self, now: Instant) {
        self.gap = self.began.replace(now).map(|before| now - before);
    }

    /// The frame that started last is done.
    pub fn end(&mut self, now: Instant) {
        let (Some(began), Some(gap)) = (self.began, self.gap.take()) else {
            return;
        };
        if self.samples.len() == FRAMES {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            gap: gap.as_secs_f32() * 1000.0,
            work: (now - began).as_secs_f32() * 1000.0,
        });
        if self.shown_at.is_none_or(|at| now - at >= REFRESH) {
            self.shown_at = Some(now);
            self.shown = self.numbers();
        }
    }

    /// The speed over the last second, and the slowest frame in the graph.
    fn numbers(&self) -> Numbers {
        let (mut n, mut gaps, mut work) = (0.0, 0.0, 0.0);
        for s in self.samples.iter().rev() {
            n += 1.0;
            gaps += s.gap;
            work += s.work;
            if gaps >= 1000.0 {
                break;
            }
        }
        if gaps == 0.0 {
            return Numbers::default();
        }
        Numbers {
            fps: n * 1000.0 / gaps,
            work: work / n,
            slowest: self.samples.iter().map(|s| s.gap).fold(0.0, f32::max),
        }
    }

    /// Draws the display in the bottom left corner of `area`. A bar is one
    /// frame, as tall as the time since the frame before it.
    pub fn show(&self, ui: &egui::Ui, area: Rect) {
        let look = style::look(ui.ctx());
        let n = self.shown;
        let painter = ui.painter_at(area);
        let text =
            |s: String, size, color| painter.layout_no_wrap(s, FontId::proportional(size), color);
        let fps = text(format!("{:.0} FPS", n.fps), 15.0, look.text);
        let detail = text(
            format!("slowest {:.0} ms  ·  work {:.1} ms", n.slowest, n.work),
            12.0,
            look.text,
        );
        let graph = vec2(FRAMES as f32, 34.0);
        let size = vec2(
            graph.x + 16.0,
            graph.y + fps.size().y + detail.size().y + 18.0,
        );
        let panel = Rect::from_min_size(area.left_bottom() + vec2(8.0, -8.0 - size.y), size);
        painter.rect_filled(panel, 4.0, look.label);
        let mut at = panel.min + vec2(8.0, 5.0);
        for line in [fps, detail] {
            let h = line.size().y;
            painter.galley(at, line, look.text);
            at.y += h + 1.0;
        }
        let floor = at.y + 3.0 + graph.y;
        let first = at.x + (FRAMES - self.samples.len()) as f32;
        for (i, s) in self.samples.iter().enumerate() {
            let x = first + i as f32;
            // The full height is 50 ms.
            let h = ((s.gap / 50.0).min(1.0) * graph.y).max(1.0);
            let bar = Rect::from_min_max(pos2(x, floor - h), pos2(x + 1.0, floor));
            painter.rect_filled(bar, 0.0, bar_color(s.gap, &look));
        }
    }
}

/// Green keeps up with a 60 Hz screen, amber misses a frame, red more.
fn bar_color(gap: f32, look: &Look) -> Color32 {
    if gap < 25.0 {
        look.good
    } else if gap < 50.0 {
        look.warning
    } else {
        look.error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames with these gaps, each with 2 ms of work.
    fn run(gaps: impl IntoIterator<Item = u64>) -> Perf {
        let mut perf = Perf::default();
        let mut now = Instant::now();
        perf.begin(now);
        perf.end(now);
        for gap in gaps {
            now += Duration::from_millis(gap);
            perf.begin(now);
            perf.end(now + Duration::from_millis(2));
        }
        perf
    }

    #[test]
    fn steady_frames_give_their_rate_and_their_work() {
        let n = run([20; 100]).numbers();
        assert!((n.fps - 50.0).abs() < 0.1, "{n:?}");
        assert!((n.work - 2.0).abs() < 0.01, "{n:?}");
        assert!((n.slowest - 20.0).abs() < 0.01, "{n:?}");
    }

    #[test]
    fn one_slow_frame_shows_as_the_slowest_until_it_leaves_the_graph() {
        let slow = |after| {
            let gaps = [10; 10].into_iter().chain([250]).chain(vec![10; after]);
            run(gaps).numbers()
        };
        let n = slow(120);
        assert!((n.slowest - 250.0).abs() < 0.01, "{n:?}");
        assert!(
            (n.fps - 100.0).abs() < 0.5,
            "the last second is fine: {n:?}"
        );
        assert!(slow(FRAMES).slowest < 11.0);
    }
}
