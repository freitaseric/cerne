//! Runs an application: composition, events, timers.
use crate::document::lower;
use crate::layout::{Field, Focus, Kind, Node};
use crate::menu::{self, Menu, Popup, Shortcut};
use crate::platform::{Platform, System};
use crate::state::{self, store};
use crate::ui::Declared;
use crate::{Document, Edit, Modifier, State, Theme, Ui};
use abi::gui::{shape, Event, CTRL, SHIFT};
use alloc::{collections::BTreeMap, string::String, vec::Vec};
use canvas::{key, rect, Canvas};

/// An application, or a part of one
pub type Content = fn(&mut Ui);

/// Which state belongs to which place in the interface
#[derive(Default)]
pub(crate) struct Memory {
    /// place -> (state id, composition that last used it)
    places: BTreeMap<u64, (u64, u64)>,
    composition: u64,
    /// place -> how to write down state that outlives a reload
    pub saved: BTreeMap<u64, fn(u64, &mut Vec<u8>)>,
    /// place -> what was written down before the reload
    pub restored: BTreeMap<u64, Vec<u8>>,
}
impl Memory {
    /// All state declared with `Ui::saved`, as bytes
    fn snapshot(&self) -> Vec<u8> {
        // What the new code has not asked for yet is passed on.
        let mut all = self.restored.clone();
        for (place, write) in &self.saved {
            if let Some((id, _)) = self.places.get(place) {
                let mut bytes = Vec::new();
                write(*id, &mut bytes);
                all.insert(*place, bytes);
            }
        }
        let mut out = Vec::new();
        for (place, bytes) in all {
            out.extend(place.to_le_bytes());
            out.extend((bytes.len() as u32).to_le_bytes());
            out.extend(bytes);
        }
        out
    }
    fn restore(&mut self, mut from: &[u8]) {
        while let Some((head, rest)) = from.split_at_checked(12) {
            let place = u64::from_le_bytes(head[..8].try_into().unwrap());
            let length = u32::from_le_bytes(head[8..].try_into().unwrap()) as usize;
            let Some((bytes, rest)) = rest.split_at_checked(length) else { break };
            self.restored.insert(place, bytes.to_vec());
            from = rest;
        }
    }
    pub fn visit(&mut self, place: u64) -> Option<u64> {
        let (id, used) = self.places.get_mut(&place)?;
        *used = self.composition;
        Some(*id)
    }
    pub fn insert(&mut self, place: u64, id: u64) {
        self.places.insert(place, (id, self.composition));
    }
    /// Drop the state of everything that is no longer part of the interface.
    fn sweep(&mut self) {
        let now = self.composition;
        let saved = &mut self.saved;
        self.places.retain(|place, (id, used)| {
            if *used != now {
                state::forget(*id);
                saved.remove(place);
            }
            *used == now
        });
    }
}
impl Drop for Memory {
    fn drop(&mut self) {
        self.places.values().for_each(|p| state::forget(p.0));
    }
}

pub(crate) struct Runtime {
    content: Content,
    size: (i32, i32),
    memory: Memory,
    root: Node,
    focus: Focus,
    /// The element that input is limited to, as `Node::top` says
    top: u64,
    /// The elements it was limited to before, and what had the keyboard then
    below: Vec<(u64, Option<u64>)>,
    /// Elements with `autofocus` that have had their turn
    greeted: Vec<u64>,
    /// Where the pointer is without a button held, and what it looks like
    pointer: (i32, i32),
    shape: u64,
    /// When and where the mouse button went down
    last_down: Option<(u64, i32, i32)>,
    declared: Declared,
    /// What the system knows of the menus and the title
    told: (String, String),
    /// place -> when it is due
    due: BTreeMap<u64, u64>,
    redraw: bool,
    theme: Theme,
    /// When the next frame of an animation is due
    frame: Option<u64>,
}

const FRAME_MS: u64 = 16;
/// Two clicks within this time are a double click.
const DOUBLE_CLICK_MS: u64 = 500;
/// How many events may wait for the picture, which is slow to draw
const MAX_UNDRAWN: usize = 16;

/// State changed during composition leads to another one right away, but not
/// forever.
const MAX_ROUNDS: usize = 20;

impl Runtime {
    pub fn new(content: Content, size: (i32, i32)) -> Self {
        store(|s| s.changed.set(true));
        let root = Node::new(0, Modifier::new(), Kind::Stack, Vec::new());
        Self {
            content, size, memory: Memory::default(), root, focus: Focus::default(), top: 0, below: Vec::new(),
            greeted: Vec::new(), pointer: (-1, -1), shape: shape::ARROW, last_down: None,
            declared: Declared::default(), told: Default::default(),
            due: BTreeMap::new(), redraw: true, theme: Theme::CERNE, frame: None,
        }
    }

    pub fn snapshot(&self) -> Vec<u8> {
        self.memory.snapshot()
    }
    /// Before the first composition
    pub fn restore(&mut self, state: &[u8]) {
        self.memory.restore(state);
    }

    /// Bring the element tree up to date. True if there is something to draw.
    pub fn refresh(&mut self, now: u64, system: &mut dyn System) -> bool {
        for _ in 0..MAX_ROUNDS {
            if !store(|s| s.changed.replace(false)) {
                break;
            }
            self.memory.composition += 1;
            let mut ui = Ui::new(&mut self.memory, self.theme, now, self.size);
            (self.content)(&mut ui);
            let popup = store(|s| s.popup.borrow_mut().take());
            if let Some(popup) = popup {
                ui.popup(&popup);
                store(|s| *s.popup.borrow_mut() = Some(popup));
            }
            let (children, effects) = (ui.children, ui.effects);
            self.declared = ui.declared;
            self.theme = ui.theme;
            self.frame = ui.animating.then_some(now + FRAME_MS);
            self.memory.sweep();
            self.root = Node::new(0, Modifier::new(), Kind::Stack, children);
            self.root.lay_out(self.size.0, self.size.1);
            self.due.retain(|place, _| self.declared.timers.iter().any(|t| t.0 == *place));
            for (place, ms, _) in &self.declared.timers {
                self.due.entry(*place).or_insert(now + ms);
            }
            self.update_focus();
            self.redraw = true;
            effects.into_iter().for_each(|e| e());
            for e in store(|s| s.edits.take()) {
                self.edit(e, system);
            }
        }
        self.tell(system);
        core::mem::take(&mut self.redraw)
    }
    /// Who has the keyboard, now that the elements are others
    fn update_focus(&mut self) {
        let top = self.root.top();
        if top.key != self.top {
            if let Some(i) = self.below.iter().position(|b| b.0 == top.key) {
                // What was over it is gone, and what had the keyboard gets it back.
                self.focus.key = self.below[i].1;
                self.below.truncate(i);
            } else {
                self.below.push((self.top, self.focus.key.take()));
            }
            self.top = top.key;
        }
        if self.focus.key.is_some_and(|k| top.find(k).is_none()) {
            self.focus = Focus::default();
        }
        let mut greeted = Vec::new();
        self.root.visit(&mut |n| {
            if n.modifier.autofocus {
                greeted.push(n.key);
            }
        });
        let new = |k: &&u64| !self.greeted.contains(k) && top.find(**k).is_some();
        if let Some(&k) = greeted.iter().find(new) {
            self.focus.key = Some(k);
        }
        self.greeted = greeted;
    }
    /// Let the system know what is different for it.
    fn tell(&mut self, system: &mut dyn System) {
        let menus = menu::describe(&self.declared.menus);
        if menus != self.told.0 {
            system.set_menus(&menus);
            self.told.0 = menus;
        }
        if let Some(title) = self.declared.title.as_ref().filter(|t| **t != self.told.1) {
            system.set_title(title);
            self.told.1 = title.clone();
        }
        let (x, y) = self.pointer;
        let top = self.root.top();
        let hovered = top.at(x, y, &Node::lights_up).map(|n| n.key);
        self.redraw |= hovered != self.focus.hovered;
        self.focus.hovered = hovered;
        let on_text = matches!(top.at(x, y, &Node::is_focusable), Some(Node { kind: Kind::Field(_), .. }));
        let shape = if on_text { shape::TEXT } else { shape::ARROW };
        if core::mem::replace(&mut self.shape, shape) != shape {
            system.set_pointer(shape);
        }
    }
    pub fn draw(&self, canvas: &mut Canvas) {
        canvas.fill(rect(0, 0, self.size.0, self.size.1), self.theme.surface);
        self.root.draw(canvas, &self.focus, &self.theme);
    }

    /// Run timers that are due.
    pub fn run_timers(&mut self, now: u64) {
        if self.frame.is_some_and(|due| due <= now) {
            self.frame = None;
            store(|s| s.changed.set(true));
        }
        for (place, ms, f) in self.declared.timers.clone() {
            if self.due.get(&place).is_some_and(|&d| d <= now) {
                // From now on, so that a slow program does not fall behind.
                self.due.insert(place, now + ms);
                f();
            }
        }
    }
    /// Milliseconds until the next timer
    pub fn next_timer(&self, now: u64) -> Option<u64> {
        self.due.values().copied().chain(self.frame).min().map(|d| d.saturating_sub(now))
    }

    fn set_focus(&mut self, key: Option<u64>) {
        self.focus.key = key;
        self.redraw = true;
    }

    /// False if the application should end.
    pub fn handle(&mut self, event: Event, now: u64, system: &mut dyn System) -> bool {
        match event {
            Event::Close => match self.declared.on_close.clone() {
                Some(f) => f(),
                None => return false,
            },
            Event::Down { x, y } => self.press(x as i32, y as i32, now),
            Event::Drag { x, y } => self.point(x as i32, y as i32, true),
            // Moving away before letting go cancels a click.
            Event::Up { x, y } => {
                let pressed = self.focus.pressed.take();
                self.redraw = true;
                let hit = self.root.top().at(x as i32, y as i32, &Node::is_focusable);
                let clicked = hit.filter(|n| Some(n.key) == pressed).and_then(|n| n.modifier.on_click.clone());
                if let Some(f) = clicked {
                    f();
                }
            }
            Event::RightDown { x, y } => self.open_menu(x as i32, y as i32),
            Event::Hover { x, y } => self.pointer = (x as i32, y as i32),
            Event::Wheel { by, x, y } => {
                let by = 48 * by as i32;
                match self.root.top().at(x as i32, y as i32, &Node::scrolls).map(|n| &n.kind) {
                    Some(Kind::Scroll(state)) => state.update(|s| s.by = (s.by + by).max(0)),
                    Some(Kind::Field(f)) => f.document.update(|d| d.scroll.1 = (d.scroll.1 + by).max(0)),
                    _ => {}
                }
            }
            Event::Key { code: key::TAB, mods, .. } if !self.writes_tab(mods) => self.move_focus(mods & SHIFT != 0),
            Event::Key { code, ch, mods } => self.type_key(code, ch, mods, system),
            Event::Resize { w, h } => {
                self.size = (w as i32, h as i32);
                store(|s| s.changed.set(true));
            }
            // A dialog has to be answered first.
            Event::Menu(id) => {
                let action = menu::action(&self.declared.menus, id).filter(|_| self.top == 0);
                if let Some(f) = action {
                    f();
                }
            }
            Event::SettingsChanged => self.declared.on_settings.clone().iter().for_each(|f| f()),
            Event::Focus(_) => {}
        }
        true
    }

    /// The mouse button goes down.
    fn press(&mut self, x: i32, y: i32, now: u64) {
        let near = |&(at, px, py): &(u64, i32, i32)| now - at < DOUBLE_CLICK_MS && (px - x).abs() + (py - y).abs() < 6;
        let double = self.last_down.take().filter(near).is_some();
        if !double {
            self.last_down = Some((now, x, y));
        }
        let hit = self.root.top().at(x, y, &Node::is_focusable).map(|n| n.key);
        self.set_focus(hit);
        self.focus.pressed = hit;
        self.point(x, y, false);
        if double {
            let twice = self.root.top().at(x, y, &|n| n.modifier.on_double_click.is_some());
            let action = twice.and_then(|n| n.modifier.on_double_click.clone());
            if let Some((document, _)) = self.field() {
                document.update(Document::select_word);
            } else if let Some(f) = action {
                f();
            } else {
                return;
            }
            // Small movements must not select something else, nor is this a click.
            self.focus.pressed = None;
        }
    }
    /// Tell the element held by the mouse where the mouse is.
    fn point(&mut self, x: i32, y: i32, drag: bool) {
        let Some(node) = self.focus.pressed.and_then(|k| self.root.find(k)) else { return };
        if let Kind::Field(f) = &node.kind {
            let inner = node.inner();
            f.document.update(|d| d.move_to(d.at_point(x - inner.x, y - inner.y), drag));
        }
        if let Some(f) = node.modifier.on_pointer.clone() {
            f(x - node.rect.x, y - node.rect.y, node.rect.w, node.rect.h);
        }
    }
    /// The right mouse button goes down.
    fn open_menu(&mut self, x: i32, y: i32) {
        if menu::close_popup().is_some() {
            return;
        }
        let Some(node) = self.root.top().at(x, y, &|n| n.modifier.context_menu.is_some()) else { return };
        let items = node.modifier.context_menu.clone();
        // It is about what is under the pointer: the selected text, or a row.
        let hit = self.root.top().at(x, y, &Node::is_focusable);
        if let Some(Node { kind: Kind::Field(f), rect, .. }) = hit {
            let inner = hit.map_or(*rect, Node::inner);
            f.document.update(|d| {
                let at = d.at_point(x - inner.x, y - inner.y);
                if !d.selection().contains(&at) {
                    d.move_to(at, false);
                }
            });
        } else if let Some(f) = hit.filter(|n| n.key == node.key).and_then(|n| n.modifier.on_pointer.clone()) {
            f(x - node.rect.x, y - node.rect.y, node.rect.w, node.rect.h);
        }
        self.set_focus(hit.map(|n| n.key));
        let mut menu = Menu::default();
        items.iter().for_each(|f| f(&mut menu));
        store(|s| *s.popup.borrow_mut() = Some(Popup { at: (x, y), menu }));
    }

    fn move_focus(&mut self, backwards: bool) {
        let mut all = Vec::new();
        self.root.top().visit(&mut |n| {
            // Not what only follows the mouse, nor what is behind a dialog
            if n.is_focusable() && !n.modifier.modal && n.takes_keys() {
                all.push(n.key);
            }
        });
        if all.is_empty() {
            return;
        }
        let now = all.iter().position(|a| Some(*a) == self.focus.key);
        let next = match (now, backwards) {
            (None, false) => 0,
            (None, true) => all.len() - 1,
            (Some(i), false) => (i + 1) % all.len(),
            (Some(i), true) => (i + all.len() - 1) % all.len(),
        };
        self.set_focus(Some(all[next]));
        if let Some((document, false)) = self.field() {
            document.update(|d| d.move_to(d.text().len(), false));
        }
    }

    /// The text that has the keyboard, and whether it has many lines
    fn field(&self) -> Option<(State<Document>, bool)> {
        match &self.root.find(self.focus.key?)?.kind {
            Kind::Field(f) => Some((f.document, f.many_lines)),
            _ => None,
        }
    }
    /// Tab is a part of long texts. With Shift or Ctrl, it always moves on.
    fn writes_tab(&self, mods: u16) -> bool {
        mods & (SHIFT | CTRL) == 0 && self.field().is_some_and(|f| f.1)
    }

    fn type_key(&mut self, code: u16, ch: Option<char>, mods: u16, system: &mut dyn System) {
        let top = self.root.top();
        if top.modifier.modal {
            // Escape closes a dialog: its outermost element is the one to click.
            if code == key::ESC {
                if let Some(f) = top.modifier.on_click.clone() {
                    f();
                }
                return;
            }
            if let (Kind::Popup(_), key::UP | key::DOWN) = (&top.kind, code) {
                return self.move_focus(code == key::UP);
            }
        }
        if let Some((document, many_lines)) = self.field() {
            let command = match ch.filter(|_| mods & CTRL != 0).map(lower) {
                Some('z') if mods & SHIFT != 0 => Some(Edit::Redo),
                Some('z') => Some(Edit::Undo),
                Some('y') => Some(Edit::Redo),
                Some('x') => Some(Edit::Cut),
                Some('c') => Some(Edit::Copy),
                Some('v') => Some(Edit::Paste),
                Some('a') => Some(Edit::SelectAll),
                _ => None,
            };
            if let Some(command) = command {
                return self.edit(command, system);
            }
            if self.change(document, |d| d.key(code, ch, mods, many_lines)) {
                return;
            }
        }
        let shortcut = self.declared.shortcuts.iter().find(|s| s.0.matches(code, ch, mods));
        if let (Some((_, f)), 0) = (shortcut, self.top) {
            return f.clone()();
        }
        let Some(node) = self.focus.key.and_then(|k| self.root.find(k)) else { return };
        let (on_click, on_key) = (node.modifier.on_click.clone(), node.modifier.on_key.clone());
        if let Kind::Field(Field { on_submit: Some(f), .. }) = &node.kind {
            if ch == Some('\n') {
                return f.clone()();
            }
        }
        if let (Some('\n' | ' '), Some(f)) = (ch, on_click) {
            f();
        } else if let Some(f) = on_key {
            f(code);
        }
    }

    /// Do something to the document of the field that has the keyboard, and
    /// pass on a new text.
    fn change<R>(&mut self, document: State<Document>, f: impl FnOnce(&mut Document) -> R) -> R {
        let before = document.with(Document::version);
        let result = document.update(f);
        let node = self.focus.key.and_then(|k| self.root.find(k));
        if let Some(Node { kind: Kind::Field(Field { on_change: Some(f), .. }), .. }) = node {
            if document.with(Document::version) != before {
                f.clone()(document.with(|d| d.text().into()));
            }
        }
        result
    }
    fn edit(&mut self, command: Edit, system: &mut dyn System) {
        let Some((document, many_lines)) = self.field() else { return };
        match command {
            Edit::Undo => self.change(document, Document::undo),
            Edit::Redo => self.change(document, Document::redo),
            Edit::SelectAll => document.update(|d| d.select(0..d.text().len())),
            Edit::Cut | Edit::Copy => {
                let text: String = document.with(|d| d.text()[d.selection()].into());
                // Only cut what has arrived in the clipboard.
                if !text.is_empty() && system.copy(&text) && command == Edit::Cut {
                    self.change(document, |d| d.insert(""));
                }
            }
            Edit::Paste => {
                let text = system.paste().replace("\r\n", "\n");
                let text = if many_lines { text } else { text.replace('\n', " ") };
                if !text.is_empty() {
                    self.change(document, |d| d.insert(&text));
                }
            }
        }
    }
}

/// The main loop
pub(crate) fn run(platform: &mut impl Platform, content: Content) {
    let mut rt = Runtime::new(content, platform.size());
    rt.restore(&platform.restored());
    let (mut dirty, mut undrawn) = (false, 0);
    loop {
        rt.run_timers(platform.now_ms());
        if store(|s| s.quit.get()) {
            return;
        }
        dirty |= rt.refresh(platform.now_ms(), platform);
        // Handlers see the interface as it would be drawn, so it is brought up
        // to date for each event. The picture can wait for a few of them.
        let waiting = if dirty && undrawn < MAX_UNDRAWN { platform.event(Some(0)) } else { None };
        if waiting.is_none() && core::mem::take(&mut dirty) {
            undrawn = 0;
            rt.draw(&mut platform.canvas());
            platform.present();
            if platform.keeps_state() {
                platform.keep(rt.snapshot());
            }
        }
        undrawn += waiting.is_some() as usize;
        // Only now: the composition may have brought new timers.
        let wait = rt.next_timer(platform.now_ms());
        if let Some(mut event) = waiting.or_else(|| platform.event(wait)) {
            if let Event::Resize { w, h } = event {
                platform.resize(w as i32, h as i32);
                let (w, h) = platform.size();
                event = Event::Resize { w: w as u16, h: h as u16 };
            }
            if !rt.handle(event, platform.now_ms(), platform) {
                return;
            }
        }
    }
}

/// An application without a window, for automated tests.
pub struct TestWindow {
    rt: Runtime,
    now: u64,
    system: Recorder,
}
/// Keeps what an application gives to the system
#[derive(Default)]
struct Recorder {
    clipboard: String,
    menus: String,
    title: String,
    shape: u64,
}
impl System for Recorder {
    fn copy(&mut self, text: &str) -> bool {
        self.clipboard = text.into();
        true
    }
    fn paste(&mut self) -> String {
        self.clipboard.clone()
    }
    fn set_menus(&mut self, menus: &str) {
        self.menus = menus.into();
    }
    fn set_title(&mut self, title: &str) {
        self.title = title.into();
    }
    fn set_pointer(&mut self, shape: u64) {
        self.shape = shape;
    }
}

impl TestWindow {
    pub fn new(w: i32, h: i32, content: Content) -> Self {
        Self::reloaded(w, h, content, &[])
    }
    /// A window of the same application as it is after a hot reload, with the
    /// state that `snapshot` wrote down.
    pub fn reloaded(w: i32, h: i32, content: Content, snapshot: &[u8]) -> Self {
        let mut t = Self { rt: Runtime::new(content, (w, h)), now: 0, system: Recorder::default() };
        t.rt.restore(snapshot);
        t.rt.refresh(0, &mut t.system);
        t
    }
    /// The state declared with `Ui::saved`
    pub fn snapshot(&self) -> Vec<u8> {
        self.rt.snapshot()
    }
    /// All texts that are at least partly visible, in order
    pub fn texts(&self) -> Vec<String> {
        let mut all = Vec::new();
        self.rt.root.visit(&mut |n| match &n.kind {
            Kind::Text(t) if !n.visible.is_empty() => all.push(t.clone()),
            Kind::Field(f) if !n.visible.is_empty() => all.push(f.document.with(|d| d.text().into())),
            _ => {}
        });
        all
    }
    /// Position and size of a text: (x, y, width, height)
    pub fn find(&self, text: &str) -> Option<(i32, i32, i32, i32)> {
        let mut found = None;
        self.rt.root.visit(&mut |n| {
            let same = match &n.kind {
                Kind::Text(t) => t == text,
                Kind::Field(f) => f.document.with(|d| d.text() == text || d.text().is_empty() && f.hint == text),
                _ => false,
            };
            if same && found.is_none() && !n.visible.is_empty() {
                found = Some((n.rect.x, n.rect.y, n.rect.w, n.rect.h));
            }
        });
        found
    }
    /// False if the application has ended.
    pub fn send(&mut self, event: Event) -> bool {
        let goes_on = self.rt.handle(event, self.now, &mut self.system);
        self.rt.refresh(self.now, &mut self.system);
        goes_on && !store(|s| s.quit.take())
    }
    fn middle(&self, text: &str) -> (i16, i16) {
        let (x, y, w, h) = self.find(text).unwrap_or_else(|| panic!("{text:?} is not visible in {:?}", self.texts()));
        ((x + w / 2) as i16, (y + h / 2) as i16)
    }
    /// Click on a text, a button's label, or a field (by text or hint). Time
    /// passes before it, so that it is not the second half of a double click.
    pub fn click(&mut self, text: &str) {
        let (x, y) = self.middle(text);
        self.now += DOUBLE_CLICK_MS;
        self.send(Event::Down { x, y });
        self.send(Event::Up { x, y });
    }
    pub fn double_click(&mut self, text: &str) {
        let (x, y) = self.middle(text);
        self.click(text);
        self.send(Event::Down { x, y });
        self.send(Event::Up { x, y });
    }
    pub fn right_click(&mut self, text: &str) {
        let (x, y) = self.middle(text);
        self.send(Event::RightDown { x, y });
    }
    /// Press a key such as "Ctrl+S"; see `Ui::shortcut`.
    pub fn keys(&mut self, keys: &str) {
        let s = Shortcut::parse(keys).unwrap_or_else(|| panic!("{keys:?} is not a key"));
        self.send(Event::Key { code: s.code, ch: s.ch, mods: s.mods });
    }
    /// Choose an item of the application's menus.
    pub fn choose(&mut self, label: &str) {
        let all = self.rt.declared.menus.iter().flat_map(|m| &m.1.items);
        let n = all.map(|i| i.as_ref().is_some_and(|i| i.label == label)).position(|same| same);
        let n = n.unwrap_or_else(|| panic!("no {label:?} in the menus:\n{}", self.system.menus));
        self.send(Event::Menu(n as u16 + 1));
    }
    /// The user changes the size of the window.
    pub fn resize(&mut self, w: i32, h: i32) {
        self.send(Event::Resize { w: w as u16, h: h as u16 });
    }
    /// The title, if the application has set one
    pub fn title(&self) -> &str {
        &self.system.title
    }
    pub fn clipboard(&self) -> &str {
        &self.system.clipboard
    }
    /// The menus as the system gets them; see `abi::gui::MENU`
    pub fn menus(&self) -> &str {
        &self.system.menus
    }
    /// What the pointer looks like, one of `abi::gui::shape`
    pub fn pointer(&self) -> u64 {
        self.system.shape
    }
    pub fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.send(Event::Key { code: 0, ch: Some(c), mods: 0 });
        }
    }
    pub fn press(&mut self, code: u16) {
        self.send(Event::Key { code, ch: None, mods: 0 });
    }
    /// Let time pass.
    pub fn advance(&mut self, ms: u64) {
        for _ in 0..ms {
            self.now += 1;
            self.rt.run_timers(self.now);
            self.rt.refresh(self.now, &mut self.system);
        }
    }
    /// How many values the application remembers right now
    pub fn remembered(&self) -> usize {
        self.rt.memory.places.len()
    }
    pub fn pixels(&self) -> Vec<u32> {
        let (w, h) = self.rt.size;
        let mut pixels = alloc::vec![0; (w * h) as usize];
        self.rt.draw(&mut Canvas::new(&mut pixels, w, h));
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Delivers events at set times and ends when it would wait forever.
    struct Script {
        now: u64,
        events: Vec<(u64, Event)>,
        pixels: Vec<u32>,
    }
    impl System for Script {}
    impl Platform for Script {
        fn size(&self) -> (i32, i32) {
            (100, 100)
        }
        fn canvas(&mut self) -> Canvas<'_> {
            Canvas::new(&mut self.pixels, 100, 100)
        }
        fn present(&mut self) {}
        fn event(&mut self, wait: Option<u64>) -> Option<Event> {
            let due = self.events.first().map(|e| e.0);
            match (wait.map(|w| self.now + w), due) {
                (None, None) => Some(Event::Close),
                (Some(t), d) if d.is_none_or(|d| t < d) => {
                    self.now = t;
                    None
                }
                (_, d) => {
                    self.now = d.unwrap();
                    Some(self.events.remove(0).1)
                }
            }
        }
        fn now_ms(&self) -> u64 {
            self.now
        }
    }

    fn work(ui: &mut Ui) {
        let (on, n) = (ui.remember(|| false), ui.remember(|| 0));
        ui.button("start", move || on.set(true));
        if on.get() && n.get() < 5 {
            ui.every(10, move || n.update(|n| *n += 1));
        }
    }
    #[test]
    fn a_timer_starts_without_another_event() {
        let events = vec![(100, Event::Down { x: 5, y: 5 }), (200, Event::Up { x: 5, y: 5 })];
        let mut s = Script { now: 0, events, pixels: vec![0; 10_000] };
        run(&mut s, work);
        assert_eq!(s.now, 250);
    }
}
