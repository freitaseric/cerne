//! What composable functions work with.
use crate::layout::{Field, Kind, Node};
use crate::runtime::Memory;
use crate::state::{Effect, Handler, State};
use crate::{theme, Align, Arrange, Modifier};
use alloc::{boxed::Box, collections::BTreeMap, rc::Rc, string::String, vec::Vec};
use core::panic::Location;

/// The interface under construction.
///
/// Everything remembered belongs to a place in the source code and, in loops
/// and repeated calls, to a count. If items of a list can move or disappear,
/// wrap each one in [`Ui::key`], or their state ends up with their neighbors.
pub struct Ui<'a> {
    pub(crate) memory: &'a mut Memory,
    /// Identifies the surrounding element
    group: u64,
    counts: BTreeMap<u64, u32>,
    pub(crate) children: Vec<Node>,
    pub(crate) effects: Vec<Effect>,
    pub(crate) timers: Vec<(u64, u64, Handler)>,
}

/// FNV-1a
fn hash(seed: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(seed ^ 0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

impl<'a> Ui<'a> {
    pub(crate) fn new(memory: &'a mut Memory) -> Self {
        Self { memory, group: 0, counts: BTreeMap::new(), children: Vec::new(), effects: Vec::new(), timers: Vec::new() }
    }
    fn place(&mut self, at: &Location) -> u64 {
        let mut h = hash(self.group, at.file().as_bytes());
        h = hash(h, &at.line().to_le_bytes());
        h = hash(h, &at.column().to_le_bytes());
        let count = self.counts.entry(h).or_insert(0);
        *count += 1;
        hash(h, &count.to_le_bytes())
    }
    /// Run `content` inside another element and return its children.
    fn inside(&mut self, group: u64, content: impl FnOnce(&mut Ui)) -> Vec<Node> {
        let outer = (core::mem::replace(&mut self.group, group), core::mem::take(&mut self.counts));
        let siblings = core::mem::take(&mut self.children);
        content(self);
        (self.group, self.counts) = outer;
        core::mem::replace(&mut self.children, siblings)
    }

    // --- State

    /// State that is created once and kept as long as this call is part of the
    /// interface.
    #[track_caller]
    pub fn remember<T: 'static>(&mut self, init: impl FnOnce() -> T) -> State<T> {
        let place = self.place(Location::caller());
        self.remember_at(place, init)
    }
    fn remember_at<T: 'static>(&mut self, place: u64, init: impl FnOnce() -> T) -> State<T> {
        if let Some(id) = self.memory.visit(place) {
            return State::from_id(id);
        }
        // `init` may take long or use other state; nothing is borrowed here.
        let state = State::new(init());
        self.memory.insert(place, state.id());
        state
    }
    /// Give the state inside `content` the identity of `key`, such as the id of
    /// a list item, rather than that of its position.
    #[track_caller]
    pub fn key(&mut self, key: impl core::fmt::Display, content: impl FnOnce(&mut Ui)) {
        let at = Location::caller();
        let text = alloc::format!("{key}");
        let mut h = hash(self.group, text.as_bytes());
        h = hash(h, &[at.line().to_le_bytes(), at.column().to_le_bytes()].concat());
        let mut children = self.inside(h, content);
        self.children.append(&mut children);
    }
    /// Run `effect` after the first composition, and again whenever `key` is
    /// different from the last time. For loading data, for example.
    #[track_caller]
    pub fn launched_effect<K: PartialEq + 'static>(&mut self, key: K, effect: impl FnOnce() + 'static) {
        let place = self.place(Location::caller());
        let last = self.remember_at(place, || None::<K>);
        if last.with(|l| l.as_ref() != Some(&key)) {
            last.update_silently(|l| *l = Some(key));
            self.effects.push(Box::new(effect));
        }
    }
    /// Run `f` every `ms` milliseconds while this call is part of the interface.
    #[track_caller]
    pub fn every(&mut self, ms: u64, f: impl Fn() + 'static) {
        let place = self.place(Location::caller());
        self.timers.push((place, ms.max(1), Rc::new(f)));
    }

    // --- Layout

    fn add(&mut self, key: u64, modifier: Modifier, kind: Kind, children: Vec<Node>) {
        self.children.push(Node::new(key, modifier, kind, children));
    }
    /// Children from top to bottom
    #[track_caller]
    pub fn column(&mut self, modifier: Modifier, content: impl FnOnce(&mut Ui)) {
        let key = self.place(Location::caller());
        let children = self.inside(key, content);
        self.add(key, modifier, Kind::Column, children);
    }
    /// Children from left to right
    #[track_caller]
    pub fn row(&mut self, modifier: Modifier, content: impl FnOnce(&mut Ui)) {
        let key = self.place(Location::caller());
        let children = self.inside(key, content);
        self.add(key, modifier, Kind::Row, children);
    }
    /// Children on top of each other
    #[track_caller]
    pub fn stack(&mut self, modifier: Modifier, content: impl FnOnce(&mut Ui)) {
        let key = self.place(Location::caller());
        let children = self.inside(key, content);
        self.add(key, modifier, Kind::Stack, children);
    }
    /// A column that can be taller than its space and scrolls with the wheel
    #[track_caller]
    pub fn scroll_column(&mut self, modifier: Modifier, content: impl FnOnce(&mut Ui)) {
        let key = self.place(Location::caller());
        let offset = self.remember_at(key, || 0);
        let children = self.inside(key, content);
        self.add(key, modifier, Kind::Scroll(offset), children);
    }
    /// Empty space that pushes its neighbors apart
    #[track_caller]
    pub fn spacer(&mut self) {
        let key = self.place(Location::caller());
        self.add(key, Modifier::new().weight(1), Kind::Stack, Vec::new());
    }
    #[track_caller]
    pub fn divider(&mut self) {
        let key = self.place(Location::caller());
        self.add(key, Modifier::new().fill_width().height(1).background(theme::LINE), Kind::Stack, Vec::new());
    }

    // --- Elements

    #[track_caller]
    pub fn text(&mut self, text: impl Into<String>) {
        self.text_with(Modifier::new(), text);
    }
    #[track_caller]
    pub fn title(&mut self, text: impl Into<String>) {
        self.text_with(Modifier::new().scale(2), text);
    }
    #[track_caller]
    pub fn text_with(&mut self, modifier: Modifier, text: impl Into<String>) {
        let key = self.place(Location::caller());
        self.add(key, modifier, Kind::Text(text.into()), Vec::new());
    }
    #[track_caller]
    fn label_box(&mut self, modifier: Modifier, ink: u32, label: String) {
        let key = self.place(Location::caller());
        let children = self.inside(key, |ui| ui.text_with(Modifier::new().color(ink), label));
        let modifier = modifier.padding_xy(14, 6).align(Align::Center).arrange(Arrange::Center);
        self.add(key, modifier, Kind::Row, children);
    }
    /// The main action
    #[track_caller]
    pub fn button(&mut self, label: impl Into<String>, on_click: impl Fn() + 'static) {
        self.label_box(Modifier::new().background(theme::ACCENT).on_click(on_click), theme::ON_ACCENT, label.into());
    }
    /// A less prominent action
    #[track_caller]
    pub fn outlined_button(&mut self, label: impl Into<String>, on_click: impl Fn() + 'static) {
        let m = Modifier::new().background(theme::PANEL).border(theme::LINE).on_click(on_click);
        self.label_box(m, theme::INK, label.into());
    }
    /// A button that cannot be used now
    #[track_caller]
    pub fn disabled_button(&mut self, label: impl Into<String>) {
        self.label_box(Modifier::new().background(theme::PANEL), theme::FAINT, label.into());
    }
    /// The caller owns the value: `on_change` receives the wish to change it.
    #[track_caller]
    pub fn checkbox(&mut self, label: impl Into<String>, checked: bool, on_change: impl Fn(bool) + 'static) {
        let key = self.place(Location::caller());
        let children = self.inside(key, |ui| {
            let (back, edge) = if checked { (theme::ACCENT, theme::ACCENT) } else { (theme::FIELD, theme::FAINT) };
            let square = Modifier::new().size(16, 16).background(back).border(edge);
            ui.stack(square.align(Align::Center).arrange(Arrange::Center), |ui| {
                if checked {
                    ui.stack(Modifier::new().size(8, 8).background(theme::ON_ACCENT), |_| {});
                }
            });
            ui.text(label);
        });
        let m = Modifier::new().gap(8).padding_xy(4, 4).align(Align::Center).on_click(move || on_change(!checked));
        self.add(key, m, Kind::Row, children);
    }
    /// One line of text to edit. Like in Compose, the caller owns the value:
    /// show `value`, and store what `on_change` receives.
    #[track_caller]
    pub fn text_field(&mut self, modifier: Modifier, value: &str, hint: &str, on_change: impl Fn(String) + 'static) {
        self.add_field(modifier, value, hint, Rc::new(on_change), None, Location::caller());
    }
    /// Like `text_field`, with something to do on Enter
    #[track_caller]
    pub fn text_field_submit(
        &mut self, modifier: Modifier, value: &str, hint: &str, on_change: impl Fn(String) + 'static,
        on_submit: impl Fn() + 'static,
    ) {
        self.add_field(modifier, value, hint, Rc::new(on_change), Some(Rc::new(on_submit)), Location::caller());
    }
    fn add_field(
        &mut self, mut m: Modifier, value: &str, hint: &str, on_change: Rc<dyn Fn(String)>,
        on_submit: Option<Handler>, at: &Location,
    ) {
        let key = self.place(at);
        if m.padding == [0; 4] {
            m = m.padding_xy(8, 6);
        }
        m.background.get_or_insert(theme::FIELD);
        m.border.get_or_insert(theme::LINE);
        let field = Field { value: value.into(), hint: hint.into(), on_change, on_submit };
        self.add(key, m, Kind::Field(field), Vec::new());
    }
    /// `part` of `whole`, as a bar
    #[track_caller]
    pub fn progress(&mut self, part: u32, whole: u32) {
        let key = self.place(Location::caller());
        let m = Modifier::new().fill_width().height(10).border(theme::LINE);
        self.add(key, m, Kind::Progress(part.min(whole), whole.max(1)), Vec::new());
    }
}
