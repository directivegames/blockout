//! The menu bar without a mouse: Alt or F10 opens it, Alt and a menu's first
//! letter opens that menu, the arrow keys move, Enter picks, Esc closes.
//! egui draws the menus and lets the mouse go from one to the next.

use egui::{EventFilter, Id, Key, Popup, Response};

/// The menus, in order, with the key that opens each together with Alt.
const MENUS: [(&str, Key); 5] = [
    ("File", Key::F),
    ("Edit", Key::E),
    ("View", Key::V),
    ("Play", Key::P),
    ("Help", Key::H),
];

#[derive(Default)]
pub struct MenuKeys {
    /// Alt is down, and nothing else happened since it went down.
    alt: bool,
    /// A menu of the bar was open when this frame began.
    open: bool,
    /// The menus' popups, as last drawn.
    popups: Vec<Id>,
    /// The item the keys are at, in the open menu.
    item: Option<usize>,
    /// How many items the open menu has that can be picked.
    items: usize,
}

impl MenuKeys {
    /// Reads the keys. Call it before drawing the bar. `on` is false while
    /// something else, such as a question, has the keys.
    pub fn begin(&mut self, ui: &egui::Ui, on: bool) {
        let ctx = ui.ctx();
        let open = self
            .popups
            .iter()
            .position(|id| Popup::is_id_open(ctx, *id));
        let to = if on { self.asked_for(ui, open) } else { None };
        match (open, to) {
            (Some(i), Some(to)) if i == to => Popup::close_all(ctx),
            (_, Some(to)) => {
                if let Some(id) = self.popups.get(to) {
                    Popup::open_id(ctx, *id);
                    self.item = Some(0);
                }
            }
            (Some(i), None) => self.walk(ui, i),
            (None, None) => self.item = None,
        }
        self.open = open.is_some();
        self.popups.clear();
        self.items = 0;
    }

    /// The menu that Alt or F10 asks for.
    fn asked_for(&mut self, ui: &egui::Ui, open: Option<usize>) -> Option<usize> {
        ui.input(|i| {
            let mods = i.modifiers;
            let alt = mods.alt && !mods.ctrl && !mods.shift;
            if alt && let Some(menu) = MENUS.iter().position(|(_, k)| i.key_pressed(*k)) {
                self.alt = false;
                return Some(menu);
            }
            // Alt with another key or the mouse is not a tap, and neither is
            // going to another window with Alt+Tab.
            let other = i.pointer.any_down()
                || !i.focused
                || i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }));
            let went_down = i.events.iter().any(
                |e| matches!(e, egui::Event::ModifiersChanged(m) if m.alt && !m.ctrl && !m.shift),
            );
            let tap = (self.alt || went_down) && !other;
            let tapped = tap && !mods.any();
            self.alt = tap && alt;
            (tapped || i.key_pressed(Key::F10)).then(|| open.unwrap_or(0))
        })
    }

    fn walk(&mut self, ui: &egui::Ui, open: usize) {
        let pressed = |k| ui.input(|i| i.key_pressed(k));
        let menus = self.popups.len();
        let last = self.items.saturating_sub(1);
        if pressed(Key::ArrowRight) || pressed(Key::ArrowLeft) {
            let step = if pressed(Key::ArrowRight) {
                1
            } else {
                menus - 1
            };
            Popup::open_id(ui.ctx(), self.popups[(open + step) % menus]);
            self.item = Some(0);
        } else if pressed(Key::ArrowDown) {
            self.item = Some(self.item.map_or(0, |i| if i >= last { 0 } else { i + 1 }));
        } else if pressed(Key::ArrowUp) {
            self.item = Some(self.item.map_or(last, |i| i.checked_sub(1).unwrap_or(last)));
        } else if pressed(Key::Home) {
            self.item = Some(0);
        } else if pressed(Key::End) {
            self.item = Some(last);
        }
    }

    /// Draws the next menu of the bar. `content` passes each of its items
    /// through [`MenuKeys::item`].
    pub fn menu(&mut self, ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui, &mut Self)) {
        let (name, _) = MENUS[self.popups.len()];
        let button = ui.button(name);
        let popup = Popup::menu(&button);
        let id = popup.get_id();
        self.popups.push(id);
        // The mouse goes from an open menu to the next without a click. It
        // has to move: resting on a menu, it must not undo what the keys do.
        let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        if button.hovered() && moved && !Popup::is_id_open(ui.ctx(), id) && self.open {
            Popup::open_id(ui.ctx(), id);
            self.item = None;
        }
        popup.show(|ui| content(ui, self));
    }

    /// Takes in an item of the open menu, and gives it the keyboard if the
    /// keys are at it. Enter then clicks it.
    pub fn item(&mut self, ui: &egui::Ui, item: Response) -> Response {
        if !item.enabled() {
            return item;
        }
        if self.item == Some(self.items) {
            item.request_focus();
            // The arrow keys are for the menu, not for going to other things.
            let all = EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: false,
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(item.id, all));
        }
        self.items += 1;
        if item.clicked() {
            item.surrender_focus();
            self.item = None;
            // Used up: what the item opens must not take it as well.
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
            ui.close();
        }
        item
    }
}

#[cfg(test)]
impl MenuKeys {
    pub fn open_menu(&self, ctx: &egui::Context) -> Option<&'static str> {
        let open = |id: &Id| Popup::is_id_open(ctx, *id);
        self.popups.iter().position(open).map(|i| MENUS[i].0)
    }
}
