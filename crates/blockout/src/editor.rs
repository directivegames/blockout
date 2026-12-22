//! The open level and everything done to it: edits with undo, selection,
//! the tool in hand, the views' cameras, saving and reloading. No window
//! code: the UI calls these methods.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};

use blockout_core::command::{Command, History};
use blockout_core::geom::{Aabb, Built, build, piece_bounds};
use blockout_core::hull::Hull;
use blockout_core::level::{Level, MarkerType, Piece, Preset, Role};
use blockout_core::{Floor, Floors, Pictures, Report, check};
use glam::{Vec2, Vec3};

/// What a click or drag in a view does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Select,
    Room,
    Block,
    Ramp,
    Stairs,
    Pillar,
    Opening,
    Cut,
    Brush,
    Curve,
    Lift,
    JumpPad,
    Teleporter,
    Marker(MarkerType),
    Lamp,
    Note,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Room => "Room",
            Tool::Block => "Block",
            Tool::Ramp => "Ramp",
            Tool::Stairs => "Stairs",
            Tool::Pillar => "Pillar",
            Tool::Opening => "Door",
            Tool::Cut => "Hole",
            Tool::Brush => "Brush",
            Tool::Curve => "Arch",
            Tool::Lift => "Lift",
            Tool::JumpPad => "Jump pad",
            Tool::Teleporter => "Teleporter",
            Tool::Marker(MarkerType::Spawn) => "Spawn",
            Tool::Marker(MarkerType::Start) => "Start",
            Tool::Marker(MarkerType::Goal) => "Goal",
            Tool::Marker(MarkerType::Checkpoint) => "Checkpoint",
            Tool::Marker(MarkerType::Enemy) => "Enemy",
            Tool::Marker(MarkerType::Pickup) => "Pickup",
            Tool::Marker(MarkerType::Camera) => "Camera",
            Tool::Lamp => "Lamp",
            Tool::Note => "Note",
        }
    }

    /// The tool is used by dragging out a rectangle (else by clicking).
    pub fn drags_area(self) -> bool {
        matches!(
            self,
            Tool::Room
                | Tool::Block
                | Tool::Ramp
                | Tool::Stairs
                | Tool::Cut
                | Tool::Brush
                | Tool::Curve
                | Tool::Lift
                | Tool::JumpPad
                | Tool::Teleporter
        )
    }

    pub fn hint(self) -> &'static str {
        match self {
            Tool::Select => "Click to select, drag to move. Shift adds to the selection.",
            Tool::Room | Tool::Block | Tool::Ramp | Tool::Stairs | Tool::Cut => {
                "Drag out the footprint in the plan view."
            }
            Tool::Brush => "Drag out the footprint, then drag its corners for any angle.",
            Tool::Curve => "Drag out the footprint of an arch.",
            Tool::Lift | Tool::JumpPad | Tool::Teleporter => {
                "Drag out the footprint, then drag the round handle to where it takes the player."
            }
            Tool::Marker(MarkerType::Spawn) => {
                "Another place a player can appear. Click where it goes."
            }
            Tool::Opening => "Click on a room's wall in the plan view to cut a door.",
            Tool::Lamp => "Click where it hangs. Play mode shows its light.",
            Tool::Pillar | Tool::Marker(_) | Tool::Note => "Click where it goes.",
        }
    }
}

/// Which views the middle of the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Split,
    ThreeD,
    Plan,
}

/// The 3D view's camera: it orbits a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Orbit {
    pub target: Vec3,
    pub distance: f32,
    /// Radians clockwise from north (seen from above).
    pub yaw: f32,
    /// Radians; negative looks down.
    pub pitch: f32,
}

impl Orbit {
    /// The direction the camera looks.
    pub fn forward(&self) -> Vec3 {
        Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            -self.yaw.cos() * self.pitch.cos(),
        )
    }

    pub fn eye(&self) -> Vec3 {
        self.target - self.forward() * self.distance
    }

    /// Looks at `b` from the south-west, above.
    pub fn frame(b: &Aabb) -> Self {
        let size = b.size().length().max(4.0);
        Self {
            target: b.center(),
            distance: size * 1.1,
            yaw: 35f32.to_radians(),
            pitch: -38f32.to_radians(),
        }
    }
}

/// The plan view's camera: centre and zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanCam {
    /// World (x, z) at the middle of the view.
    pub center: Vec2,
    /// Pixels per metre.
    pub scale: f32,
}

/// A drag in progress, with the level as it was when it began.
#[derive(Debug, Clone)]
pub struct Drag {
    pub before: Level,
    pub label: String,
}

/// The checks running on a level, off the window's thread.
struct Checking {
    report: Receiver<Report>,
    /// What they run on.
    level: Level,
    since: Instant,
    /// Asked for again after a change, so they must run once more.
    again: bool,
}

pub struct Editor {
    pub level: Level,
    pub history: History,
    pub path: Option<PathBuf>,
    /// The level as last saved or loaded, to tell unsaved changes.
    saved: Level,
    pub built: Built,
    /// What the checks found when they last ran: when the level was opened,
    /// or at the last [`Editor::build_checks`].
    pub report: Report,
    /// The level that `report` is about.
    checked: Level,
    /// The level has changed since, so `report` may be wrong.
    pub checks_old: bool,
    checking: Option<Checking>,
    /// Names of the selected pieces.
    pub selection: Vec<String>,
    pub tool: Tool,
    pub layout: Layout,
    pub orbit: Orbit,
    pub plan: PlanCam,
    /// Plan view: draw only shapes below this height.
    pub cut: Option<f32>,
    pub floors: Floors,
    /// The floor being worked on: the plan view and the piece list show only
    /// this one. `None` is all floors.
    floor: Option<Floor>,
    /// Plan view: outline the floor below.
    pub show_below: bool,
    pub hide_ceilings: bool,
    /// Leave out the walls players do not see.
    pub hide_blockers: bool,
    /// Where the pictures of the materials are.
    pub pictures: Pictures,
    pub show_reach: bool,
    pub drag: Option<Drag>,
    pub plan_drag: Option<crate::plan_view::PlanDrag>,
    /// What the plan view drew last.
    pub plan_layer: Option<crate::plan_view::Layer>,
    pub drag3: Option<crate::view3d::Drag3>,
    /// A short message for the status bar, and when it was set.
    pub notice: Option<(String, Instant)>,
    /// Bumped whenever what the 3D view draws changes.
    pub scene_version: u64,
    /// The last change, to merge a run of small changes (dragging a number)
    /// into one undo step.
    last_change: Option<(String, Instant)>,
    /// The file's time when last read or written, to notice outside edits.
    file_time: Option<SystemTime>,
    last_poll: Instant,
    /// Paths of recent play runs, drawn as trails.
    pub trails: Vec<Vec<Vec3>>,
    /// Asked to frame the level in both views on the next frame.
    pub frame_pending: bool,
    /// Where the plan view was drawn last, in points.
    pub plan_rect: Option<egui::Rect>,
}

impl Editor {
    pub fn new(level: Level, path: Option<PathBuf>) -> Self {
        let built = build(&level);
        let report = check(&level);
        let orbit = built
            .bounds
            .map(|b| Orbit::frame(&b))
            .unwrap_or(Orbit::frame(&Aabb::new(
                Vec3::splat(-8.0),
                Vec3::splat(8.0),
            )));
        let file_time = path.as_deref().and_then(modified);
        let floors = Floors::of(&level);
        let first = floors.at(level.start().map_or(0.0, |m| m.y));
        // A level with this many has them all over its walls, and they would
        // cover what the player sees.
        let blockers = level
            .pieces
            .iter()
            .filter(|p| p.role() == Some(Role::Blocker));
        let hide_blockers = blockers.count() > 20;
        let pictures = path.as_deref().map(Pictures::beside);
        Self {
            saved: level.clone(),
            checked: level.clone(),
            checks_old: false,
            floor: Some(floors.list()[first].clone()),
            floors,
            show_below: true,
            level,
            history: History::default(),
            path,
            built,
            report,
            checking: None,
            selection: Vec::new(),
            tool: Tool::Select,
            layout: Layout::Split,
            orbit,
            plan: PlanCam {
                center: Vec2::ZERO,
                scale: 20.0,
            },
            cut: None,
            hide_ceilings: true,
            hide_blockers,
            pictures: pictures.unwrap_or_default(),
            show_reach: true,
            drag: None,
            plan_drag: None,
            plan_layer: None,
            drag3: None,
            notice: None,
            scene_version: 1,
            last_change: None,
            file_time,
            last_poll: Instant::now(),
            trails: Vec::new(),
            frame_pending: true,
            plan_rect: None,
        }
    }

    /// A new level with a room and a player start, to begin from.
    pub fn starter() -> Level {
        let mut level = Level::new("New level", Preset::Fps);
        level.pieces.push(Piece::Room(blockout_core::level::Room {
            name: "room_1".into(),
            w: 10.0,
            d: 8.0,
            ..Default::default()
        }));
        level
            .pieces
            .push(Piece::Marker(blockout_core::level::Marker {
                name: "start".into(),
                z: 2.0,
                ..Default::default()
            }));
        level
    }

    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let level = Level::load(path)?;
        Ok(Self::new(level, Some(path.to_path_buf())))
    }

    /// A level that is in no file yet, and would be lost.
    pub fn unsaved(level: Level) -> Self {
        let mut ed = Self::new(level, None);
        ed.saved = Level::default();
        ed
    }

    pub fn dirty(&self) -> bool {
        self.level != self.saved
    }

    pub fn title(&self) -> String {
        let name = self
            .path
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into());
        format!("{}{name} - Blockout", if self.dirty() { "• " } else { "" })
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    /// The level changed: rebuild its shapes. The checks wait for
    /// [`Editor::build_checks`].
    pub fn changed(&mut self) {
        self.built = build(&self.level);
        self.checks_old = !same_to_checks(&self.level, &self.checked);
        self.selection.retain(|n| self.level.find(n).is_some());
        self.floors = Floors::of(&self.level);
        if let Some(shown) = &self.floor {
            // Renamed or gone: the one at its height takes its place.
            let i = self
                .floors
                .find(&shown.name)
                .unwrap_or_else(|| self.floors.at(shown.y));
            self.floor = Some(self.floors.list()[i].clone());
        }
        self.follow_selection();
        self.scene_version += 1;
    }

    /// Checks the level as it is now, on a thread of its own: a big level
    /// takes longer than a frame, and the window must not wait.
    pub fn build_checks(&mut self) {
        if let Some(running) = &mut self.checking {
            running.again = !same_to_checks(&running.level, &self.level);
            return;
        }
        let (tx, report) = channel();
        let level = self.level.clone();
        std::thread::spawn(move || {
            // Nobody listens any more once another level is open.
            let _ = tx.send(check(&level));
        });
        self.checking = Some(Checking {
            report,
            level: self.level.clone(),
            since: Instant::now(),
            again: false,
        });
    }

    /// Takes the report of checks that are done. The window calls this
    /// every frame.
    pub fn poll_checks(&mut self) {
        let Some(running) = &self.checking else {
            return;
        };
        let report = match running.report.try_recv() {
            Ok(report) => report,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.checking = None;
                self.say("The checks stopped on an error. Change something and build again.");
                return;
            }
        };
        let Some(done) = self.checking.take() else {
            return;
        };
        self.report = report;
        self.checked = done.level;
        self.checks_old = !same_to_checks(&self.level, &self.checked);
        self.scene_version += 1;
        if done.again {
            self.build_checks();
        } else {
            self.say(format!(
                "Built: {} errors, {} warnings.",
                self.report.errors(),
                self.report.warnings()
            ));
        }
    }

    /// The checks have been running long enough to say so.
    pub fn checks_are_slow(&self) -> bool {
        self.checking
            .as_ref()
            .is_some_and(|c| c.since.elapsed() > Duration::from_millis(300))
    }

    /// Runs the checks and waits for them, for tests.
    #[cfg(test)]
    pub fn finish_checks(&mut self) {
        self.build_checks();
        while self.checking.is_some() {
            self.poll_checks();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The place of the floor on screen in [`Editor::floors`]; `None` shows
    /// all of them.
    pub fn floor_shown(&self) -> Option<usize> {
        self.floors.find(&self.floor.as_ref()?.name)
    }

    /// Whether `piece` is on the floor on screen.
    pub fn on_floor(&self, piece: &Piece) -> bool {
        self.floor_shown()
            .is_none_or(|f| self.floors.of_piece(&self.level, piece) == f)
    }

    fn set_floor(&mut self, floor: Option<usize>) {
        let floor = floor.map(|i| self.floors.list()[i].clone());
        if floor != self.floor {
            self.floor = floor;
            // A cut through the other floor would hide all of this one.
            self.cut = None;
        }
    }

    /// Shows one floor, or all with `None`. Pieces on others are no longer
    /// selected.
    pub fn show_floor(&mut self, floor: Option<usize>) {
        self.set_floor(floor);
        let mut selection = std::mem::take(&mut self.selection);
        selection.retain(|n| self.level.get(n).is_some_and(|p| self.on_floor(p)));
        self.selection = selection;
        self.scene_version += 1;
    }

    /// Goes one floor up (1) or down (-1).
    pub fn step_floor(&mut self, by: isize) {
        let last = self.floors.list().len() - 1;
        let to = match self.floor_shown() {
            Some(f) => f.saturating_add_signed(by).min(last),
            None if by > 0 => 0,
            None => last,
        };
        self.show_floor(Some(to));
    }

    /// Adds a floor at `y`, or on top of the highest, and shows it.
    pub fn add_floor(&mut self, y: Option<f32>) {
        let before = self.floors.clone();
        self.seal();
        let name = String::new();
        if self.run("Add floor", vec![Command::AddFloor { name, y }]) {
            let new = self
                .floors
                .list()
                .iter()
                .position(|f| before.find(&f.name).is_none());
            self.show_floor(new);
        }
    }

    /// The names of the pieces on a floor.
    pub fn pieces_on(&self, floor: usize) -> Vec<String> {
        self.level
            .pieces
            .iter()
            .filter(|p| self.floors.of_piece(&self.level, p) == floor)
            .map(|p| p.name().to_string())
            .collect()
    }

    /// Takes a floor away, alone or with everything on it.
    pub fn remove_floor(&mut self, floor: usize, with_pieces: bool) {
        let name = self.floors.list()[floor].name.clone();
        let mut names = self.pieces_on(floor);
        // First the floor: without its rooms the level may no longer have it.
        let mut commands = vec![Command::RemoveFloor { name: name.clone() }];
        if with_pieces && !names.is_empty() {
            // Doors go with their room.
            names.retain(|n| !matches!(self.level.get(n), Some(Piece::Opening(_))));
            commands.push(Command::Delete { names });
        }
        self.seal();
        if self.run(&format!("Delete floor {name}"), commands) {
            self.say(format!("Deleted floor {name} (Ctrl+Z to undo)."));
        }
    }

    /// Goes to the floor of the selected pieces, if none is on this one.
    fn follow_selection(&mut self) {
        let Some(shown) = self.floor_shown() else {
            return;
        };
        let on: Vec<usize> = self
            .selection
            .iter()
            .filter_map(|n| self.level.get(n))
            .map(|p| self.floors.of_piece(&self.level, p))
            .collect();
        if let Some(&first) = on.first()
            && !on.contains(&shown)
        {
            self.set_floor(Some(first));
        }
    }

    /// The height a new thing at (x, z) stands at, on the floor on screen.
    pub fn ground_at(&self, x: f32, z: f32) -> f32 {
        let below = self.cut.unwrap_or(f32::INFINITY);
        match self.floor_shown() {
            Some(f) => self.floors.ground(&self.built, f, x, z, below),
            None => self.floor_at(x, z, below),
        }
    }

    /// Applies commands as one undo step. A run of the same change within
    /// a second (dragging a number) merges into one step.
    pub fn run(&mut self, label: &str, commands: Vec<Command>) -> bool {
        let now = Instant::now();
        let merge = self
            .last_change
            .as_ref()
            .is_some_and(|(l, t)| l == label && now - *t < Duration::from_millis(1200));
        let result = if merge {
            blockout_core::command::apply_all(&mut self.level, &commands)
        } else {
            self.history.apply(&mut self.level, label, &commands)
        };
        match result {
            Ok(applied) => {
                self.last_change = Some((label.to_string(), now));
                if !applied.created.is_empty() {
                    self.selection = applied.created.clone();
                }
                self.changed();
                true
            }
            Err(e) => {
                self.say(format!("{e:#}"));
                false
            }
        }
    }

    /// Ends merging: the next change starts a new undo step.
    pub fn seal(&mut self) {
        self.last_change = None;
    }

    pub fn undo(&mut self) {
        self.seal();
        if let Some(label) = self.history.undo(&mut self.level) {
            self.say(format!("Undid: {label}"));
            self.changed();
        }
    }

    pub fn redo(&mut self) {
        self.seal();
        if let Some(label) = self.history.redo(&mut self.level) {
            self.say(format!("Redid: {label}"));
            self.changed();
        }
    }

    /// Starts a drag: changes until [`Editor::end_drag`] are one undo step.
    pub fn begin_drag(&mut self, label: &str) {
        self.seal();
        self.drag = Some(Drag {
            before: self.level.clone(),
            label: label.into(),
        });
    }

    /// Sets the level to the drag's start plus `commands`.
    pub fn drag_to(&mut self, commands: &[Command]) {
        let Some(drag) = &self.drag else { return };
        let mut next = drag.before.clone();
        if blockout_core::command::apply_all(&mut next, commands).is_ok() && next != self.level {
            self.level = next;
            self.changed();
        }
    }

    pub fn end_drag(&mut self) {
        if let Some(drag) = self.drag.take()
            && drag.before != self.level
        {
            self.history.push(&drag.label, drag.before);
        }
    }

    pub fn select(&mut self, name: Option<&str>, add: bool) {
        match name {
            Some(n) if add => {
                if let Some(i) = self.selection.iter().position(|s| s == n) {
                    self.selection.remove(i);
                } else {
                    self.selection.push(n.to_string());
                }
            }
            Some(n) => self.selection = vec![n.to_string()],
            None if !add => self.selection.clear(),
            None => {}
        }
        self.follow_selection();
        self.scene_version += 1;
    }

    /// Selects these pieces, such as the ones a problem is about, and shows
    /// their floor. The report may still name a piece just deleted.
    pub fn select_all(&mut self, mut names: Vec<String>) {
        names.retain(|n| self.level.find(n).is_some());
        self.selection = names;
        self.follow_selection();
        self.scene_version += 1;
    }

    pub fn selected_indices(&self) -> Vec<usize> {
        self.selection
            .iter()
            .filter_map(|n| self.level.find(n))
            .collect()
    }

    pub fn delete_selection(&mut self) {
        if self.selection.is_empty() {
            return;
        }
        let names = self.selection.clone();
        self.seal();
        self.run(
            &format!("Delete {}", names.join(", ")),
            vec![Command::Delete { names }],
        );
    }

    pub fn duplicate_selection(&mut self) {
        if self.selection.is_empty() {
            return;
        }
        let names = self.selection.clone();
        self.seal();
        let step = (self.level.grid * 8.0).max(1.0);
        self.run(
            "Duplicate",
            vec![Command::Duplicate {
                names,
                by: [step, 0.0, step],
            }],
        );
    }

    pub fn nudge(&mut self, by: [f32; 3]) {
        if self.selection.is_empty() {
            return;
        }
        let names = self.selection.clone();
        self.run("Nudge", vec![Command::Move { names, by }]);
    }

    /// The box around the selection, or the whole level.
    pub fn focus_box(&self) -> Option<Aabb> {
        let mut b: Option<Aabb> = None;
        for n in &self.selection {
            if let Some(p) = self.level.get(n)
                && let Some(pb) = piece_bounds(&self.level, p)
            {
                b = Some(b.map_or(pb, |a| a.union(&pb)));
            }
        }
        b.or(self.built.bounds)
    }

    /// The top of whatever is under (x, z) below `below`, or 0.
    pub fn floor_at(&self, x: f32, z: f32, below: f32) -> f32 {
        self.built
            .solids
            .iter()
            .filter(|s| s.role.collides())
            .filter_map(|s| s.shape.top_at(x, z))
            .filter(|&t| t <= below + 0.01)
            .fold(0.0, f32::max)
    }

    pub fn save(&mut self) -> anyhow::Result<()> {
        let Some(path) = self.path.clone() else {
            anyhow::bail!("no file name yet");
        };
        self.save_as(&path)
    }

    pub fn save_as(&mut self, path: &Path) -> anyhow::Result<()> {
        self.pictures.save(&self.level, path, false)?;
        self.level.save(path)?;
        self.pictures = Pictures::beside(path);
        self.path = Some(path.to_path_buf());
        self.saved = self.level.clone();
        self.file_time = modified(path);
        self.say(format!("Saved {}", path.display()));
        Ok(())
    }

    /// Reloads the file if something else (the command line, an AI agent,
    /// a text editor) changed it. The reload is one undo step.
    pub fn poll_file(&mut self) -> bool {
        if self.last_poll.elapsed() < Duration::from_millis(400) {
            return false;
        }
        self.last_poll = Instant::now();
        let Some(path) = self.path.clone() else {
            return false;
        };
        let now = modified(&path);
        if now.is_none() || now == self.file_time {
            return false;
        }
        self.file_time = now;
        match Level::load(&path) {
            Ok(level) if level != self.level => {
                self.seal();
                let before = std::mem::replace(&mut self.level, level);
                self.history.push("Changed on disk", before);
                self.saved = self.level.clone();
                self.changed();
                self.say("The file changed on disk and was reloaded (Ctrl+Z to undo).");
                true
            }
            Ok(_) => false,
            Err(e) => {
                self.say(format!(
                    "The file changed on disk but could not be read: {e:#}"
                ));
                false
            }
        }
    }

    /// Whether the views show pieces of this role.
    pub fn shows(&self, role: Role) -> bool {
        role != Role::Blocker || !self.hide_blockers
    }

    pub fn piece_at_plan(&self, x: f32, z: f32) -> Option<String> {
        // Markers and notes first, then the smallest piece under the point,
        // so a block on a room's floor wins over the room.
        let p = Vec3::new(x, 0.0, z);
        let mut best: Option<(f32, String)> = None;
        for piece in &self.level.pieces {
            let Some(b) = piece_bounds(&self.level, piece) else {
                continue;
            };
            if self.cut.is_some_and(|c| b.min.y >= c) || !self.on_floor(piece) {
                continue;
            }
            if piece.role().is_some_and(|r| !self.shows(r)) {
                continue;
            }
            // The box around these is larger than they are.
            if let Piece::Brush(q) = piece
                && Hull::new(&q.corners()).is_none_or(|h| h.column(x, z).is_none())
            {
                continue;
            }
            let inside = p.x >= b.min.x && p.x <= b.max.x && p.z >= b.min.z && p.z <= b.max.z;
            if !inside {
                continue;
            }
            let mut area = b.size().x * b.size().z;
            match piece {
                Piece::Marker(_) | Piece::Lamp(_) | Piece::Note(_) => area *= 0.01,
                Piece::Opening(_) => area *= 0.05,
                Piece::Room(r) => {
                    // A room is picked on its walls or empty floor only.
                    area += r.w * r.d * 10.0;
                }
                _ => {}
            }
            if best.as_ref().is_none_or(|(a, _)| area < *a) {
                best = Some((area, piece.name().to_string()));
            }
        }
        best.map(|(_, n)| n)
    }

    /// The piece a 3D ray hits first.
    pub fn piece_at_ray(&self, origin: Vec3, dir: Vec3) -> Option<String> {
        let mut best: Option<(f32, usize)> = None;
        if let Some((i, t)) = self.built.ray(origin, dir, |s| self.shows(s.role)) {
            best = Some((t, self.built.solids[i].piece));
        }
        for (i, piece) in self.level.pieces.iter().enumerate() {
            if !matches!(
                piece,
                Piece::Marker(_)
                    | Piece::Lamp(_)
                    | Piece::Note(_)
                    | Piece::Opening(_)
                    | Piece::JumpPad(_)
                    | Piece::Teleporter(_)
            ) {
                continue;
            }
            if let Some(b) = piece_bounds(&self.level, piece)
                && let Some(t) = b.ray(origin, dir)
                && best.is_none_or(|(bt, _)| t < bt + 0.05)
            {
                best = Some((t, i));
            }
        }
        best.map(|(_, i)| self.level.pieces[i].name().to_string())
    }
}

/// Whether the checks would say the same about both. Notes, lamps, names of the
/// level and its floors, and the grid do not matter to them.
fn same_to_checks(a: &Level, b: &Level) -> bool {
    let checked = |p: &&Piece| !matches!(p, Piece::Note(_) | Piece::Lamp(_));
    let pieces = a.pieces.iter().filter(checked);
    a.player == b.player && pieces.eq(b.pieces.iter().filter(checked))
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}
