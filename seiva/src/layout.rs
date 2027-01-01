//! Elements, and how they are measured, placed and drawn.
use crate::state::{Handler, State};
use crate::{Align, Arrange, Modifier, Theme};
use alloc::{rc::Rc, string::String, vec, vec::Vec};
use canvas::{rect, text_width, Canvas, Rect, CH};

pub(crate) struct Field {
    pub value: String,
    pub hint: String,
    pub on_change: Rc<dyn Fn(String)>,
    pub on_submit: Option<Handler>,
}
pub(crate) enum Kind {
    Column,
    Row,
    Stack,
    /// Holds how far it is scrolled
    Scroll(State<i32>),
    Text(String),
    Field(Field),
    Progress(u32, u32),
    Canvas(Rc<dyn Fn(&mut Canvas, Rect)>),
}

pub(crate) struct Node {
    pub key: u64,
    pub modifier: Modifier,
    pub kind: Kind,
    pub children: Vec<Node>,
    pub rect: Rect,
    /// What can be seen of it
    pub visible: Rect,
    /// What of the surroundings may be drawn on, for shadows
    clip: Rect,
    lines: Vec<String>,
    /// Of a scrolling column: height of everything in it
    content_h: i32,
}

/// Stands for "as tall as you like" inside scrolling columns
const ENDLESS: i32 = 1 << 24;

/// What draws the keyboard focus and the text cursor
#[derive(Clone, Copy, Default)]
pub(crate) struct Focus {
    pub key: Option<u64>,
    /// In characters
    pub cursor: usize,
    /// The element that the mouse button is held on
    pub pressed: Option<u64>,
}

impl Node {
    pub fn new(key: u64, modifier: Modifier, kind: Kind, children: Vec<Node>) -> Self {
        let none = Rect::default();
        Self { key, modifier, kind, children, rect: none, visible: none, clip: none, lines: Vec::new(), content_h: 0 }
    }
    fn scale(&self) -> i32 {
        self.modifier.scale.max(1)
    }
    pub fn is_focusable(&self) -> bool {
        let m = &self.modifier;
        m.on_click.is_some() || m.on_pointer.is_some() || m.on_key.is_some() || matches!(self.kind, Kind::Field(_))
    }

    pub fn takes_keys(&self) -> bool {
        self.modifier.on_click.is_some() || self.modifier.on_key.is_some() || matches!(self.kind, Kind::Field(_))
    }

    /// Decide on a size within `max`. `exact` overrides the element's wishes.
    fn measure(&mut self, max: (i32, i32), exact: (Option<i32>, Option<i32>)) {
        let m = self.modifier.clone();
        let [l, t, r, b] = m.padding;
        let pick = |exact: Option<i32>, own: Option<i32>, max: i32| exact.or(own.map(|w| w.min(max)));
        let (w, h) = (pick(exact.0, m.width, max.0), pick(exact.1, m.height, max.1));
        let inner = ((w.unwrap_or(max.0) - l - r).max(0), (h.unwrap_or(max.1) - t - b).max(0));

        let content = match &self.kind {
            Kind::Text(text) => {
                let scale = self.scale();
                self.lines = wrap(text, inner.0 / scale);
                let widest = self.lines.iter().map(|l| text_width(l)).max().unwrap_or(0);
                (widest * scale, self.lines.len() as i32 * CH * scale)
            }
            Kind::Field(_) => (160.min(inner.0), CH),
            Kind::Progress(..) | Kind::Canvas(_) => (inner.0, 0),
            Kind::Stack => {
                self.children.iter_mut().for_each(|c| c.measure(inner, (None, None)));
                let size = |f: fn(&Rect) -> i32| self.children.iter().map(|c| f(&c.rect)).max().unwrap_or(0);
                (size(|r| r.w), size(|r| r.h))
            }
            Kind::Column => self.measure_line(inner, true),
            Kind::Row => self.measure_line(inner, false),
            Kind::Scroll(_) => {
                let (w, h) = self.measure_line((inner.0, ENDLESS), true);
                self.content_h = h;
                (w, h.min(inner.1))
            }
        };
        let size = |set: Option<i32>, fill: bool, max: i32, content: i32| match set {
            Some(v) => v,
            None if fill && max < ENDLESS / 2 => max,
            None => content.min(max),
        };
        self.rect.w = size(w, m.fill_width, max.0, content.0 + l + r).max(0);
        self.rect.h = size(h, m.fill_height, max.1, content.1 + t + b).max(0);
    }

    /// Children one after the other; those with weight share what is left.
    fn measure_line(&mut self, inner: (i32, i32), column: bool) -> (i32, i32) {
        // `along` the line and `across` it
        let (along, across) = if column { (inner.1, inner.0) } else { (inner.0, inner.1) };
        let turn = |along: i32, across: i32| if column { (across, along) } else { (along, across) };
        let length = |r: &Rect| if column { r.h } else { r.w };
        let gaps = self.modifier.gap * (self.children.len() as i32 - 1).max(0);
        let mut left = (along - gaps).max(0);
        let endless = along >= ENDLESS / 2;
        for c in &mut self.children {
            if c.modifier.weight == 0 || endless {
                c.measure(turn(left, across), (None, None));
                left = (left - length(&c.rect)).max(0);
            }
        }
        let mut shares: i32 = self.children.iter().map(|c| c.modifier.weight).sum();
        if !endless {
            for c in self.children.iter_mut().filter(|c| c.modifier.weight > 0) {
                let part = left * c.modifier.weight / shares;
                shares -= c.modifier.weight;
                left -= part;
                let exact = if column { (None, Some(part)) } else { (Some(part), None) };
                c.measure(turn(part, across), exact);
            }
        }
        let total = self.children.iter().map(|c| length(&c.rect)).sum::<i32>() + gaps;
        let widest = self.children.iter().map(|c| if column { c.rect.w } else { c.rect.h }).max().unwrap_or(0);
        turn(total, widest)
    }

    fn place(&mut self, x: i32, y: i32, clip: Rect) {
        let (x, y) = (x + self.modifier.offset.0, y + self.modifier.offset.1);
        (self.rect.x, self.rect.y) = (x, y);
        self.clip = clip;
        self.visible = self.rect.intersect(clip);
        let [l, t, r, b] = self.modifier.padding;
        let inner = rect(x + l, y + t, (self.rect.w - l - r).max(0), (self.rect.h - t - b).max(0));
        let m = &self.modifier;
        let shift = |align: Align, room: i32| match align {
            Align::Start => 0,
            Align::Center => room / 2,
            Align::End => room,
        };
        let (align, arrange, gap) = (m.align, m.arrange, m.gap);
        let start = |room: i32| match arrange {
            Arrange::Start | Arrange::SpaceBetween => 0,
            Arrange::Center => room / 2,
            Arrange::End => room,
        };
        match &self.kind {
            Kind::Stack => {
                for c in &mut self.children {
                    let (dx, dy) = (shift(align, inner.w - c.rect.w), start(inner.h - c.rect.h));
                    c.place(inner.x + dx, inner.y + dy, clip.intersect(inner));
                }
            }
            Kind::Column | Kind::Row | Kind::Scroll(_) => {
                let column = !matches!(self.kind, Kind::Row);
                let n = self.children.len() as i32;
                let length = |r: &Rect| if column { r.h } else { r.w };
                let used: i32 = self.children.iter().map(|c| length(&c.rect)).sum::<i32>() + gap * (n - 1).max(0);
                let mut room = length(&inner) - used;
                let mut at = start(room.max(0));
                if let Kind::Scroll(offset) = &self.kind {
                    // Content may have become shorter since the last time.
                    let most = (self.content_h - inner.h).max(0);
                    at = -offset.update_silently(|o| {
                        *o = (*o).clamp(0, most);
                        *o
                    });
                    room = 0;
                }
                let extra = if arrange == Arrange::SpaceBetween && n > 1 { room.max(0) / (n - 1) } else { 0 };
                for c in &mut self.children {
                    let (dx, dy) = if column {
                        (shift(align, inner.w - c.rect.w), at)
                    } else {
                        (at, shift(align, inner.h - c.rect.h))
                    };
                    c.place(inner.x + dx, inner.y + dy, clip.intersect(inner));
                    at += length(&c.rect) + gap + extra;
                }
            }
            _ => {}
        }
    }

    pub fn lay_out(&mut self, w: i32, h: i32) {
        self.measure((w, h), (Some(w), Some(h)));
        self.place(0, 0, rect(0, 0, w, h));
    }

    pub fn draw(&self, canvas: &mut Canvas, focus: &Focus, theme: &Theme) {
        if self.visible.is_empty() {
            return;
        }
        let m = &self.modifier;
        let focused = focus.key == Some(self.key);
        if m.elevation > 0 {
            let c = &mut canvas.clipped(self.clip);
            let below = rect(self.rect.x, self.rect.y + (m.elevation + 1) / 2, self.rect.w, self.rect.h);
            for i in 0..m.elevation {
                c.round(below.grow(i), m.radius + i, 0, 48 / (m.elevation as u32 + 1), None);
            }
        }
        {
            let c = &mut canvas.clipped(self.visible);
            if let Some(color) = m.background {
                let down = focus.pressed == Some(self.key) && !matches!(self.kind, Kind::Field(_));
                let color = if down { darker(color) } else { color };
                if m.radius > 0 {
                    c.round(self.rect, m.radius, color, 255, None);
                } else {
                    c.fill(self.rect, color);
                }
            }
            if let Some(color) = m.border {
                outline(c, self.rect, m.radius, color);
            }
            let [l, t, r, b] = m.padding;
            let inner = rect(self.rect.x + l, self.rect.y + t, self.rect.w - l - r, self.rect.h - t - b);
            match &self.kind {
                Kind::Text(_) => {
                    let (scale, color) = (self.scale(), m.color.unwrap_or(theme.on_surface));
                    for (i, line) in self.lines.iter().enumerate() {
                        let y = inner.y + i as i32 * CH * scale;
                        let end = c.smooth_text(inner.x, y, line, color, scale);
                        if m.strike {
                            c.fill(rect(inner.x, y + CH * scale / 2, end - inner.x, scale), color);
                        }
                    }
                }
                Kind::Field(f) => {
                    let cursor = if focused { focus.cursor } else { 0 };
                    let shown = &f.value[first_visible(&f.value, cursor, inner.w)..];
                    let y = inner.y + (inner.h - CH) / 2;
                    let c = &mut c.clipped(rect(inner.x - 1, self.rect.y, inner.w + 2, self.rect.h));
                    if f.value.is_empty() {
                        c.smooth_text(inner.x, y, &f.hint, theme.on_surface_variant, 1);
                    } else {
                        c.smooth_text(inner.x, y, shown, m.color.unwrap_or(theme.on_surface), 1);
                    }
                    if focused {
                        let after = &f.value[byte_at(&f.value, cursor)..];
                        let x = inner.x + text_width(&shown[..shown.len() - after.len()]);
                        c.fill(rect(x - 1, y, 1, CH), theme.primary);
                    }
                }
                Kind::Progress(part, whole) => {
                    let w = (inner.w - 2) as i64 * *part as i64 / *whole as i64;
                    c.round(rect(inner.x + 1, inner.y + 1, w as i32, inner.h - 2), m.radius, theme.primary, 255, None);
                }
                Kind::Canvas(paint) => paint(&mut c.clipped(inner), inner),
                _ => {}
            }
        }
        self.children.iter().for_each(|child| child.draw(canvas, focus, theme));
        let c = &mut canvas.clipped(self.visible);
        if let (Kind::Scroll(offset), true) = (&self.kind, self.content_h > self.rect.h) {
            let (view, all) = (self.rect.h, self.content_h);
            let size = (view * view / all).max(16);
            let y = offset.get() * (view - size) / (all - view).max(1);
            c.fill(rect(self.rect.x + self.rect.w - 4, self.rect.y + y.min(view - size), 3, size), theme.outline_variant);
        }
        if focused {
            let ring = if m.background == Some(theme.primary) { theme.on_surface } else { theme.primary };
            outline(c, self.rect, m.radius, ring);
        }
    }

    /// The topmost element at a position that satisfies `want`
    pub fn at(&self, x: i32, y: i32, want: &dyn Fn(&Node) -> bool) -> Option<&Node> {
        if !self.visible.contains(x, y) {
            return None;
        }
        self.children.iter().rev().find_map(|c| c.at(x, y, want)).or_else(|| want(self).then_some(self))
    }
    pub fn find(&self, key: u64) -> Option<&Node> {
        if self.key == key {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(key))
    }
    /// The element that input is limited to: the last modal one, or all
    pub fn top(&self) -> &Node {
        let mut top = self;
        self.visit(&mut |n| {
            if n.modifier.modal {
                top = n;
            }
        });
        top
    }
    /// Every element, in reading order
    pub fn visit<'a>(&'a self, f: &mut dyn FnMut(&'a Node)) {
        f(self);
        self.children.iter().for_each(|c| c.visit(f));
    }
    /// The character position in a field that a click at `x` means
    pub fn cursor_at(&self, x: i32, focus: &Focus) -> usize {
        let Kind::Field(f) = &self.kind else { return 0 };
        let inner_w = self.rect.w - self.modifier.padding[0] - self.modifier.padding[2];
        let cursor = if focus.key == Some(self.key) { focus.cursor } else { 0 };
        let first = first_visible(&f.value, cursor, inner_w);
        let mut room = x - self.rect.x - self.modifier.padding[0];
        // A click on the right half of a character means the place after it.
        let passed = f.value[first..].chars().take_while(|&c| {
            let w = char_width(c);
            room -= w;
            room >= -w / 2
        });
        f.value[..first].chars().count() + passed.count()
    }
}

fn outline(c: &mut Canvas, r: Rect, radius: i32, color: u32) {
    if radius > 0 {
        c.round(r, radius, color, 255, Some(1));
    } else {
        c.frame(r, color);
    }
}

fn char_width(c: char) -> i32 {
    text_width(c.encode_utf8(&mut [0; 4]))
}
/// Where the character number `n` of a text begins
fn byte_at(text: &str, n: usize) -> usize {
    text.char_indices().nth(n).map_or(text.len(), |(i, _)| i)
}
/// Where the part of a field's text that is shown begins, so that the cursor is
/// in view
fn first_visible(text: &str, cursor: usize, width: i32) -> usize {
    let before = &text[..byte_at(text, cursor)];
    let mut room = width;
    let fitting = before.char_indices().rev().take_while(|&(_, c)| {
        room -= char_width(c);
        room >= 0
    });
    fitting.last().map_or(before.len(), |(i, _)| i)
}
fn darker(color: u32) -> u32 {
    (color >> 1 & 0x7F7F7F) + (color >> 2 & 0x3F3F3F)
}

/// Break text into lines that fit into `width`, between words if possible. Each
/// has at least one character.
fn wrap(text: &str, width: i32) -> Vec<String> {
    let space = text_width(" ");
    let mut lines = vec![];
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut used = 0;
        for word in paragraph.split(' ') {
            if !line.is_empty() && used + space + text_width(word) > width {
                lines.push(core::mem::take(&mut line));
                used = 0;
            } else if !line.is_empty() {
                line.push(' ');
                used += space;
            }
            for c in word.chars() {
                if !line.is_empty() && used + char_width(c) > width {
                    lines.push(core::mem::take(&mut line));
                    used = 0;
                }
                line.push(c);
                used += char_width(c);
            }
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_breaks_and_scrolls_by_width() {
        let w = |n: &str| text_width(n);
        assert_eq!(wrap("um dois três", w("um dois")), ["um dois", "três"]);
        assert_eq!(wrap("açaí\n\nabcdef", w("açaí")), ["açaí", "", "abcd", "ef"]);
        assert_eq!(wrap("ab", 0), ["a", "b"]);
        // The cursor is after the "d", and three characters fit before it.
        assert_eq!(first_visible("çbcdef", 4, w("bcd")), "ç".len());
        assert_eq!(first_visible("çbcdef", 2, w("bcd")), 0);
    }
}
