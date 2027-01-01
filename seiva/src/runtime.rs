//! Runs an application: composition, events, timers.
use crate::layout::{Focus, Kind, Node};
use crate::platform::Platform;
use crate::state::{self, store, Handler};
use crate::{Modifier, Theme, Ui};
use abi::gui::{Event, CTRL, SHIFT};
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
    timers: Vec<(u64, u64, Handler)>,
    /// place -> when it is due
    due: BTreeMap<u64, u64>,
    redraw: bool,
    theme: Theme,
    /// When the next frame of an animation is due
    frame: Option<u64>,
}

const FRAME_MS: u64 = 16;

/// State changed during composition leads to another one right away, but not
/// forever.
const MAX_ROUNDS: usize = 20;

impl Runtime {
    pub fn new(content: Content, size: (i32, i32)) -> Self {
        store(|s| s.changed.set(true));
        let root = Node::new(0, Modifier::new(), Kind::Stack, Vec::new());
        Self {
            content, size, memory: Memory::default(), root, focus: Focus::default(), timers: Vec::new(),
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
    pub fn refresh(&mut self, now: u64) -> bool {
        for _ in 0..MAX_ROUNDS {
            if !store(|s| s.changed.replace(false)) {
                break;
            }
            self.memory.composition += 1;
            let mut ui = Ui::new(&mut self.memory, self.theme, now);
            (self.content)(&mut ui);
            let (children, effects, timers) = (ui.children, ui.effects, ui.timers);
            self.theme = ui.theme;
            self.frame = ui.animating.then_some(now + FRAME_MS);
            self.memory.sweep();
            self.root = Node::new(0, Modifier::new(), Kind::Stack, children);
            self.root.lay_out(self.size.0, self.size.1);
            self.timers = timers;
            self.due.retain(|place, _| self.timers.iter().any(|t| t.0 == *place));
            for (place, ms, _) in &self.timers {
                self.due.entry(*place).or_insert(now + ms);
            }
            if self.focus.key.is_some_and(|k| self.root.top().find(k).is_none()) {
                self.focus = Focus::default();
            }
            self.keep_cursor_inside();
            self.redraw = true;
            effects.into_iter().for_each(|e| e());
        }
        core::mem::take(&mut self.redraw)
    }
    /// The application may have shortened a field's text.
    fn keep_cursor_inside(&mut self) {
        let node = self.focus.key.and_then(|k| self.root.find(k));
        if let Some(Node { kind: Kind::Field(f), .. }) = node {
            self.focus.cursor = self.focus.cursor.min(f.value.chars().count());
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
        for (place, ms, f) in self.timers.clone() {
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

    fn set_focus(&mut self, key: Option<u64>, cursor: usize) {
        (self.focus.key, self.focus.cursor) = (key, cursor);
        self.redraw = true;
    }

    /// False if the application should end.
    pub fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::Close => return false,
            Event::Down { x, y } => {
                let (x, y) = (x as i32, y as i32);
                let hit = self.root.top().at(x, y, &Node::is_focusable).map(|n| (n.key, n.cursor_at(x, &self.focus)));
                let (key, cursor) = hit.map_or((None, 0), |(k, c)| (Some(k), c));
                self.set_focus(key, cursor);
                self.focus.pressed = key;
                self.point(x, y);
            }
            Event::Drag { x, y } => self.point(x as i32, y as i32),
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
            Event::Wheel { by, x, y } => {
                let scrolls = |n: &Node| matches!(n.kind, Kind::Scroll(_));
                if let Some(Node { kind: Kind::Scroll(offset), .. }) = self.root.top().at(x as i32, y as i32, &scrolls) {
                    offset.update(|o| *o = (*o + 48 * by as i32).max(0));
                }
            }
            Event::Key { code: key::TAB, mods, .. } => self.move_focus(mods & SHIFT != 0),
            Event::Key { code, ch, mods } => self.type_key(code, ch, mods),
            Event::Focus(_) => {}
        }
        true
    }

    /// Tell the element held by the mouse where the mouse is.
    fn point(&mut self, x: i32, y: i32) {
        let Some(node) = self.focus.pressed.and_then(|k| self.root.find(k)) else { return };
        if let Some(f) = node.modifier.on_pointer.clone() {
            f(x - node.rect.x, y - node.rect.y, node.rect.w, node.rect.h);
        }
    }

    fn move_focus(&mut self, backwards: bool) {
        let mut all = Vec::new();
        self.root.top().visit(&mut |n| {
            // Not what only follows the mouse, nor what is behind a dialog
            if n.is_focusable() && !n.modifier.modal && n.takes_keys() {
                let end = if let Kind::Field(f) = &n.kind { f.value.chars().count() } else { 0 };
                all.push((n.key, end));
            }
        });
        if all.is_empty() {
            return;
        }
        let now = all.iter().position(|a| Some(a.0) == self.focus.key);
        let next = match (now, backwards) {
            (None, false) => 0,
            (None, true) => all.len() - 1,
            (Some(i), false) => (i + 1) % all.len(),
            (Some(i), true) => (i + all.len() - 1) % all.len(),
        };
        self.set_focus(Some(all[next].0), all[next].1);
    }

    fn type_key(&mut self, code: u16, ch: Option<char>, mods: u16) {
        // Escape closes a dialog: its outermost element is the one to click.
        let top = self.root.top();
        if code == key::ESC && top.modifier.modal {
            if let Some(f) = top.modifier.on_click.clone() {
                f();
            }
            return;
        }
        let Some(node) = self.focus.key.and_then(|k| self.root.find(k)) else { return };
        let Kind::Field(field) = &node.kind else {
            if let (Some('\n' | ' '), Some(f)) = (ch, node.modifier.on_click.clone()) {
                f();
            } else if let Some(f) = node.modifier.on_key.clone() {
                f(code);
            }
            return;
        };
        let mut text: Vec<char> = field.value.chars().collect();
        let mut cursor = self.focus.cursor.min(text.len());
        let (on_change, on_submit) = (field.on_change.clone(), field.on_submit.clone());
        let mut changed = true;
        match (code, ch) {
            (key::BACKSPACE, _) if cursor > 0 => {
                cursor -= 1;
                text.remove(cursor);
            }
            (key::DELETE, _) if cursor < text.len() => drop(text.remove(cursor)),
            (key::BACKSPACE | key::DELETE, _) => changed = false,
            (_, Some('\n')) => {
                if let Some(f) = on_submit {
                    f();
                }
                return;
            }
            (_, Some(c)) if mods & CTRL == 0 && !c.is_control() => {
                text.insert(cursor, c);
                cursor += 1;
            }
            _ => {
                changed = false;
                cursor = match code {
                    key::LEFT => cursor.saturating_sub(1),
                    key::RIGHT => (cursor + 1).min(text.len()),
                    key::HOME => 0,
                    key::END => text.len(),
                    _ => return,
                };
            }
        }
        self.focus.cursor = cursor;
        self.redraw = true;
        if changed {
            on_change(text.into_iter().collect::<String>());
        }
    }
}

/// The main loop
pub(crate) fn run(platform: &mut impl Platform, content: Content) {
    let mut rt = Runtime::new(content, platform.size());
    rt.restore(&platform.restored());
    loop {
        rt.run_timers(platform.now_ms());
        if store(|s| s.quit.get()) {
            return;
        }
        if rt.refresh(platform.now_ms()) {
            rt.draw(&mut platform.canvas());
            platform.present();
            if platform.keeps_state() {
                platform.keep(rt.snapshot());
            }
        }
        // Only now: the composition may have brought new timers.
        let wait = rt.next_timer(platform.now_ms());
        // Handlers see the interface as it was drawn, so update it after each.
        if let Some(event) = platform.event(wait) {
            if !rt.handle(event) {
                return;
            }
        }
    }
}

/// An application without a window, for automated tests.
pub struct TestWindow {
    rt: Runtime,
    now: u64,
}

impl TestWindow {
    pub fn new(w: i32, h: i32, content: Content) -> Self {
        let mut t = Self { rt: Runtime::new(content, (w, h)), now: 0 };
        t.rt.refresh(0);
        t
    }
    /// A window of the same application as it is after a hot reload, with the
    /// state that `snapshot` wrote down.
    pub fn reloaded(w: i32, h: i32, content: Content, snapshot: &[u8]) -> Self {
        let mut t = Self { rt: Runtime::new(content, (w, h)), now: 0 };
        t.rt.restore(snapshot);
        t.rt.refresh(0);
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
            Kind::Field(f) if !n.visible.is_empty() => all.push(f.value.clone()),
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
                Kind::Field(f) => f.value == text || f.value.is_empty() && f.hint == text,
                _ => false,
            };
            if same && found.is_none() && !n.visible.is_empty() {
                found = Some((n.rect.x, n.rect.y, n.rect.w, n.rect.h));
            }
        });
        found
    }
    pub fn send(&mut self, event: Event) {
        self.rt.handle(event);
        self.rt.refresh(self.now);
    }
    /// Click on a text, a button's label, or a field (by text or hint).
    pub fn click(&mut self, text: &str) {
        let (x, y, w, h) = self.find(text).unwrap_or_else(|| panic!("{text:?} is not visible in {:?}", self.texts()));
        let (x, y) = ((x + w / 2) as i16, (y + h / 2) as i16);
        self.send(Event::Down { x, y });
        self.send(Event::Up { x, y });
    }
    pub fn type_text(&mut self, text: &str) {
        text.chars().for_each(|c| self.send(Event::Key { code: 0, ch: Some(c), mods: 0 }));
    }
    pub fn press(&mut self, code: u16) {
        self.send(Event::Key { code, ch: None, mods: 0 });
    }
    /// Let time pass.
    pub fn advance(&mut self, ms: u64) {
        for _ in 0..ms {
            self.now += 1;
            self.rt.run_timers(self.now);
            self.rt.refresh(self.now);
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
