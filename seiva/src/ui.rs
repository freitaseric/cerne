//! What composable functions work with.
use crate::layout::{Field, Kind, Node, Scrolled};
use crate::menu::{Menu, Shortcut};
use crate::runtime::Memory;
use crate::state::{Effect, Handler, State};
use crate::{Align, Arrange, Document, Modifier, Saved, Theme};
use alloc::{boxed::Box, collections::BTreeMap, rc::Rc, string::String, vec::Vec};
use core::panic::Location;
use canvas::{key, Canvas, Rect, Symbol, CAPTION, HEADING, TITLE};

/// What the application has asked for besides elements
#[derive(Default)]
pub(crate) struct Declared {
    pub timers: Vec<(u64, u64, Handler)>,
    pub menus: Vec<(String, Menu)>,
    pub shortcuts: Vec<(Shortcut, Handler)>,
    pub title: Option<String>,
    pub on_close: Option<Handler>,
    pub on_settings: Vec<Handler>,
}

/// The interface under construction.
///
/// Everything remembered belongs to a place in the source code and, in loops
/// and repeated calls, to a count. If items of a list can move or disappear,
/// wrap each one in [`Ui::key`], or their state ends up with their neighbors.
pub struct Ui<'a> {
    pub(crate) memory: &'a mut Memory,
    /// Identifies the surrounding element
    group: u64,
    /// Identifies the surrounding `key` calls only, for `saved`
    scope: u64,
    pub(crate) theme: Theme,
    now: u64,
    size: (i32, i32),
    /// Something is moving: compose again soon.
    pub(crate) animating: bool,
    counts: BTreeMap<u64, u32>,
    pub(crate) children: Vec<Node>,
    pub(crate) effects: Vec<Effect>,
    pub(crate) declared: Declared,
}

/// FNV-1a
fn hash(seed: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(seed ^ 0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

impl<'a> Ui<'a> {
    pub(crate) fn new(memory: &'a mut Memory, theme: Theme, now: u64, size: (i32, i32)) -> Self {
        Self {
            memory, theme, now, size, scope: 0, animating: false, group: 0, counts: BTreeMap::new(),
            children: Vec::new(), effects: Vec::new(), declared: Declared::default(),
        }
    }
    pub(crate) fn place(&mut self, at: &Location) -> u64 {
        let mut h = hash(self.group, at.file().as_bytes());
        h = hash(h, &at.line().to_le_bytes());
        h = hash(h, &at.column().to_le_bytes());
        let count = self.counts.entry(h).or_insert(0);
        *count += 1;
        hash(h, &count.to_le_bytes())
    }
    /// Run `content` inside another element and return its children.
    pub(crate) fn inside(&mut self, group: u64, content: impl FnOnce(&mut Ui)) -> Vec<Node> {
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
    pub(crate) fn remember_at<T: 'static>(&mut self, place: u64, init: impl FnOnce() -> T) -> State<T> {
        if let Some(id) = self.memory.visit(place) {
            return State::from_id(id);
        }
        // `init` may take long or use other state; nothing is borrowed here.
        let state = State::new(init());
        self.memory.insert(place, state.id());
        state
    }
    /// State like `remember`, which also survives a hot reload. It is known by
    /// its name, not by its place in the code, so it stays when the code is
    /// edited. Uses of one name in the same `key` share the value.
    pub fn saved<T: Saved + 'static>(&mut self, name: &str, init: impl FnOnce() -> T) -> State<T> {
        let place = hash(hash(self.scope, b"saved"), name.as_bytes());
        let restored = self.memory.restored.remove(&place);
        let state = self.remember_at(place, || restored.and_then(|b| T::load(&mut &b[..])).unwrap_or_else(init));
        self.memory.saved.insert(place, |id, out| State::<T>::from_id(id).with(|v| v.save(out)));
        state
    }

    // --- Appearance and animation

    /// The colors in use
    pub fn theme(&self) -> Theme {
        self.theme
    }
    /// Use other colors. Call it before composing the rest.
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }
    /// Milliseconds since some fixed moment. Using it makes the window compose
    /// and draw again for the next frame: the base for custom animations.
    pub fn frame_ms(&mut self) -> u64 {
        self.animating = true;
        self.now
    }
    /// A value that moves smoothly to `target` over `ms` whenever it changes.
    #[track_caller]
    pub fn animate(&mut self, target: i32, ms: u64) -> i32 {
        self.animate_with(target, ms, crate::easing::EASE_IN_OUT)
    }
    /// Like `animate`, with a curve of your own; see `easing`.
    #[track_caller]
    pub fn animate_with(&mut self, target: i32, ms: u64, curve: crate::Easing) -> i32 {
        let place = self.place(Location::caller());
        let now = self.now;
        // (from, to, start)
        let state = self.remember_at(place, || (target, target, now));
        let (from, to, start) = state.get();
        let at = |t: u64| {
            let done = if t >= ms { 1000 } else { (t * 1000 / ms) as i32 };
            from + ((to - from) as i64 * curve(done) as i64 / 1000) as i32
        };
        let value = if from == to { to } else { at(now - start) };
        if to != target {
            state.update_silently(|s| *s = (value, target, now));
            self.animating = true;
        } else if from != to {
            if now - start >= ms {
                state.update_silently(|s| s.0 = to);
                return to;
            }
            self.animating = true;
        }
        value
    }
    /// An element that you draw yourself, pixel by pixel. It is as wide as it
    /// can be; give it a height.
    #[track_caller]
    pub fn canvas(&mut self, modifier: Modifier, paint: impl Fn(&mut Canvas, Rect) + 'static) {
        let key = self.place(Location::caller());
        self.add(key, modifier, Kind::Canvas(Rc::new(paint)), Vec::new());
    }

    /// Give the state inside `content` the identity of `key`, such as the id of
    /// a list item, rather than that of its position.
    #[track_caller]
    pub fn key(&mut self, key: impl core::fmt::Display, content: impl FnOnce(&mut Ui)) {
        let at = Location::caller();
        let text = alloc::format!("{key}");
        let mut h = hash(self.group, text.as_bytes());
        h = hash(h, &[at.line().to_le_bytes(), at.column().to_le_bytes()].concat());
        let scope = self.scope;
        self.scope = hash(scope, text.as_bytes());
        let mut children = self.inside(h, content);
        self.scope = scope;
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
        self.declared.timers.push((place, ms.max(1), Rc::new(f)));
    }

    // --- The window

    /// Width and height of the window, for a layout that depends on them. They
    /// change if `app!` has a `min_size`.
    pub fn window_size(&self) -> (i32, i32) {
        self.size
    }
    /// What the title bar says, instead of the title given to `app!`
    pub fn window_title(&mut self, title: impl Into<String>) {
        self.declared.title = Some(title.into());
    }
    /// Called instead of closing the window, such as to ask whether to save.
    /// `seiva::quit` closes it.
    pub fn on_close(&mut self, f: impl Fn() + 'static) {
        self.declared.on_close = Some(Rc::new(f));
    }
    /// Called when settings of the system, such as the theme, have changed.
    pub fn on_settings_changed(&mut self, f: impl Fn() + 'static) {
        self.declared.on_settings.push(Rc::new(f));
    }

    // --- Layout

    pub(crate) fn add(&mut self, key: u64, modifier: Modifier, kind: Kind, children: Vec<Node>) {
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
        let offset = self.remember_at(key, Scrolled::default);
        let children = self.inside(key, content);
        self.add(key, modifier, Kind::Scroll(offset), children);
    }
    /// Rows to choose from, all `row_height` tall. There can be many: only those
    /// in view are composed. Give it a height or a weight.
    ///
    /// Clicks and the arrow, page, Home and End keys select; `on_select` gets
    /// None for a click below the last row. `modifier` can have a context menu,
    /// `on_double_click`, and `on_key` for the other keys: all three find the
    /// row they are about selected.
    #[track_caller]
    pub fn list(
        &mut self, modifier: Modifier, count: usize, row_height: i32, selected: Option<usize>,
        on_select: impl Fn(Option<usize>) + 'static, mut row: impl FnMut(&mut Ui, usize),
    ) {
        let key = self.place(Location::caller());
        let scroll = self.remember_at(key, Scrolled::default);
        let shown = self.remember_at(key ^ 1, || None);
        let high = row_height.max(1);
        let first = scroll.update_silently(|s| {
            // Bring a new selection into view.
            if s.view > 0 && shown.get() != selected {
                if let Some(i) = selected {
                    s.by = s.by.max((i as i32 + 1) * high - s.view).min(i as i32 * high);
                }
                shown.update_silently(|s| *s = selected);
            }
            (s.by / high) as usize
        });
        // The list cannot be taller than the window.
        let last = count.min(first + (self.size.1 / high) as usize + 2);
        let first = first.min(last);
        let theme = self.theme;
        let children = self.inside(key, |ui| {
            let skip = |ui: &mut Ui, rows: usize| ui.column(Modifier::new().height(rows as i32 * high), |_| {});
            skip(ui, first);
            for i in first..last {
                ui.key(i, |ui| {
                    let mut m = Modifier::new().fill_width().height(high).padding_xy(12, 0).gap(8).align(Align::Center);
                    m.lights_up = true;
                    if selected == Some(i) {
                        m = m.background(theme.secondary_container);
                    }
                    ui.row(m, |ui| row(ui, i));
                });
            }
            skip(ui, count - last);
        });

        let on_select = Rc::new(on_select);
        let by_key = on_select.clone();
        let (top, other) = (modifier.padding[1], modifier.on_key.clone());
        let m = modifier.gap(0).on_pointer(move |_, y, _, h| {
            let i = (y.clamp(top, h.max(top + 1) - 1) - top + scroll.get().by) / high;
            on_select(Some(i as usize).filter(|&i| i < count));
        });
        let m = m.on_key(move |code| {
            let page = (scroll.get().view / high - 1).max(1) as usize;
            let next = match (code, selected) {
                (key::HOME, _) | (key::DOWN | key::PAGE_DOWN, None) => 0,
                (key::END, _) | (key::UP | key::PAGE_UP, None) => usize::MAX,
                (key::DOWN, Some(i)) => i + 1,
                (key::UP, Some(i)) => i.saturating_sub(1),
                (key::PAGE_DOWN, Some(i)) => i + page,
                (key::PAGE_UP, Some(i)) => i.saturating_sub(page),
                _ => return other.iter().for_each(|f| f(code)),
            };
            if count > 0 {
                by_key(Some(next.min(count - 1)));
            }
        });
        self.add(key, m, Kind::Scroll(scroll), children);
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
        self.add(key, Modifier::new().fill_width().height(1).background(self.theme.outline_variant), Kind::Stack, Vec::new());
    }

    // --- Elements

    #[track_caller]
    pub fn text(&mut self, text: impl Into<String>) {
        self.text_with(Modifier::new(), text);
    }
    #[track_caller]
    pub fn title(&mut self, text: impl Into<String>) {
        self.text_with(Modifier::new().style(TITLE), text);
    }
    /// The name of a group of things
    #[track_caller]
    pub fn heading(&mut self, text: impl Into<String>) {
        self.text_with(Modifier::new().style(HEADING), text);
    }
    /// Small and faint, for what explains something else
    #[track_caller]
    pub fn caption(&mut self, text: impl Into<String>) {
        self.text_with(Modifier::new().style(CAPTION).color(self.theme.on_surface_variant), text);
    }
    #[track_caller]
    pub fn text_with(&mut self, modifier: Modifier, text: impl Into<String>) {
        let key = self.place(Location::caller());
        self.add(key, modifier, Kind::Text(text.into()), Vec::new());
    }
    /// The icon of a program of the system, by the name of its file; see
    /// `Canvas::icon`. Without a size, it is 32 x 32.
    #[track_caller]
    pub fn icon(&mut self, modifier: Modifier, name: &str) {
        let name = String::from(name);
        self.square(modifier, 32, Location::caller(), move |c, r| c.icon(r, &name));
    }
    /// A small picture in one color, that of the modifier or of text. Without a
    /// size, it is 16 x 16.
    #[track_caller]
    pub fn symbol(&mut self, modifier: Modifier, symbol: Symbol) {
        let color = modifier.color.unwrap_or(self.theme.on_surface);
        self.square(modifier, 16, Location::caller(), move |c, r| c.symbol(r, symbol, color));
    }
    fn square(&mut self, mut m: Modifier, size: i32, at: &Location, paint: impl Fn(&mut Canvas, Rect) + 'static) {
        m.width.get_or_insert(size);
        m.height.get_or_insert(size);
        let key = self.place(at);
        self.add(key, m, Kind::Canvas(Rc::new(paint)), Vec::new());
    }
    #[track_caller]
    pub(crate) fn label_box(&mut self, modifier: Modifier, ink: u32, label: String) {
        let key = self.place(Location::caller());
        let children = self.inside(key, |ui| ui.text_with(Modifier::new().color(ink), label));
        let modifier = modifier.radius(self.theme.radius).padding_xy(14, 6).align(Align::Center).arrange(Arrange::Center);
        self.add(key, modifier, Kind::Row, children);
    }
    /// The main action
    #[track_caller]
    pub fn button(&mut self, label: impl Into<String>, on_click: impl Fn() + 'static) {
        let t = self.theme;
        self.label_box(Modifier::new().background(t.primary).on_click(on_click), t.on_primary, label.into());
    }
    /// A less prominent action
    #[track_caller]
    pub fn outlined_button(&mut self, label: impl Into<String>, on_click: impl Fn() + 'static) {
        let t = self.theme;
        let m = Modifier::new().background(t.surface_container).border(t.outline).on_click(on_click);
        self.label_box(m, t.on_surface, label.into());
    }
    /// A button that cannot be used now
    #[track_caller]
    pub fn disabled_button(&mut self, label: impl Into<String>) {
        let t = self.theme;
        self.label_box(Modifier::new().background(t.surface_container), t.on_surface_variant, label.into());
    }
    /// The caller owns the value: `on_change` receives the wish to change it.
    #[track_caller]
    pub fn checkbox(&mut self, label: impl Into<String>, checked: bool, on_change: impl Fn(bool) + 'static) {
        let key = self.place(Location::caller());
        let children = self.inside(key, |ui| {
            let t = ui.theme;
            let (back, edge) = if checked { (t.primary, t.primary) } else { (t.field, t.on_surface_variant) };
            let square = Modifier::new().size(16, 16).background(back).border(edge).radius(t.radius / 4);
            ui.stack(square.align(Align::Center).arrange(Arrange::Center), |ui| {
                if checked {
                    ui.symbol(Modifier::new().size(14, 14).color(t.on_primary), Symbol::Check);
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
        self.value_field(modifier, value, hint, Rc::new(on_change), None, Location::caller());
    }
    /// Like `text_field`, with something to do on Enter
    #[track_caller]
    pub fn text_field_submit(
        &mut self, modifier: Modifier, value: &str, hint: &str, on_change: impl Fn(String) + 'static,
        on_submit: impl Fn() + 'static,
    ) {
        self.value_field(modifier, value, hint, Rc::new(on_change), Some(Rc::new(on_submit)), Location::caller());
    }
    fn value_field(
        &mut self, m: Modifier, value: &str, hint: &str, on_change: Rc<dyn Fn(String)>,
        on_submit: Option<Handler>, at: &Location,
    ) {
        let key = self.place(at);
        let document = self.remember_at(key, || Document::new(value));
        document.update_silently(|d| d.sync(value));
        let on_change = Some(on_change);
        self.add_field(key, m, Field { document, hint: hint.into(), many_lines: false, on_change, on_submit });
    }
    /// Text of many lines, which can be long. Its state is a [`Document`], with
    /// the selection and the history. Lines are not broken, so it scrolls in
    /// both directions. Give it a height or a weight.
    #[track_caller]
    pub fn text_area(&mut self, modifier: Modifier, document: State<Document>, hint: &str) {
        let key = self.place(Location::caller());
        self.add_field(key, modifier, Field { document, hint: hint.into(), many_lines: true, on_change: None, on_submit: None });
    }
    pub(crate) fn add_field(&mut self, key: u64, mut m: Modifier, field: Field) {
        if m.padding == [0; 4] {
            m = m.padding_xy(8, 6);
        }
        m.background.get_or_insert(self.theme.field);
        m.border.get_or_insert(self.theme.outline);
        if m.radius == 0 {
            m.radius = self.theme.radius / 2;
        }
        self.add(key, m, Kind::Field(field), Vec::new());
    }
    /// `part` of `whole`, as a bar
    #[track_caller]
    pub fn progress(&mut self, part: u32, whole: u32) {
        let key = self.place(Location::caller());
        let m = Modifier::new().fill_width().height(10).border(self.theme.outline).radius(self.theme.radius / 2);
        self.add(key, m, Kind::Progress(part.min(whole), whole.max(1)), Vec::new());
    }
}
