//! Elements, and how they are measured, placed and drawn.
use crate::state::{store, Handler, State};
use crate::{Align, Arrange, Document, Image, Modifier, Theme};
use alloc::{format, rc::Rc, string::String, vec, vec::Vec};
use canvas::{mix, rect, Canvas, Rect, Style};

pub(crate) struct Field {
    pub document: State<Document>,
    pub hint: String,
    pub many_lines: bool,
    pub on_change: Option<Rc<dyn Fn(String)>>,
    pub on_submit: Option<Handler>,
}
#[derive(Clone, Copy, Default)]
pub(crate) struct Scrolled {
    pub by: i32,
    /// Height of the part in view
    pub view: i32,
}
pub(crate) enum Kind {
    Column,
    Row,
    Stack,
    Scroll(State<Scrolled>),
    /// Its children are at this position, or as near as they fit into it.
    Popup((i32, i32)),
    Text(String),
    Field(Field),
    Progress(u32, u32),
    Image(Image),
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

/// Elements that look different for a while
#[derive(Clone, Copy, Default)]
pub(crate) struct Focus {
    /// The one that has the keyboard
    pub key: Option<u64>,
    /// The one that the mouse button is held on
    pub pressed: Option<u64>,
    /// The one under the pointer, if it can be clicked
    pub hovered: Option<u64>,
}

impl Node {
    pub fn new(key: u64, modifier: Modifier, kind: Kind, children: Vec<Node>) -> Self {
        let none = Rect::default();
        Self { key, modifier, kind, children, rect: none, visible: none, clip: none, lines: Vec::new(), content_h: 0 }
    }
    pub fn is_focusable(&self) -> bool {
        let m = &self.modifier;
        m.on_click.is_some() || m.on_pointer.is_some() || m.on_key.is_some() || matches!(self.kind, Kind::Field(_))
    }

    pub fn takes_keys(&self) -> bool {
        self.modifier.on_click.is_some() || self.modifier.on_key.is_some() || matches!(self.kind, Kind::Field(_))
    }
    pub fn lights_up(&self) -> bool {
        (self.modifier.on_click.is_some() || self.modifier.lights_up) && !self.modifier.modal
    }
    pub fn scrolls(&self) -> bool {
        matches!(&self.kind, Kind::Scroll(_) | Kind::Field(Field { many_lines: true, .. }))
    }
    /// Inside of the padding
    pub fn inner(&self) -> Rect {
        let ([l, t, r, b], o) = (self.modifier.padding, self.rect);
        rect(o.x + l, o.y + t, (o.w - l - r).max(0), (o.h - t - b).max(0))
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
                self.lines = match m.style.fit(text, inner.0) {
                    (part, true) if m.one_line => vec![format!("{part}…")],
                    _ => wrap(text, &m.style, inner.0),
                };
                let widest = self.lines.iter().map(|l| m.style.width(l)).max().unwrap_or(0);
                (widest, self.lines.len() as i32 * m.style.line)
            }
            Kind::Field(f) => (160.min(inner.0), if f.many_lines { 3 * (m.style.line + 2) } else { m.style.line }),
            Kind::Image(image) => {
                let (w, h) = image.size();
                image.fit((w.min(inner.0), h.min(inner.1)))
            }
            Kind::Progress(..) | Kind::Canvas(_) => (inner.0, 0),
            Kind::Stack | Kind::Popup(_) => {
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
        let inner = self.inner();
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
            Kind::Popup(at) => {
                for c in &mut self.children {
                    let (right, bottom) = (inner.w - c.rect.w, inner.h - c.rect.h);
                    c.place(inner.x + at.0.min(right).max(0), inner.y + at.1.min(bottom).max(0), clip.intersect(inner));
                }
            }
            Kind::Field(f) => f.document.update_silently(|d| d.lay_out((inner.w, inner.h), m.style, f.many_lines)),
            Kind::Column | Kind::Row | Kind::Scroll(_) => {
                let column = !matches!(self.kind, Kind::Row);
                let n = self.children.len() as i32;
                let length = |r: &Rect| if column { r.h } else { r.w };
                let used: i32 = self.children.iter().map(|c| length(&c.rect)).sum::<i32>() + gap * (n - 1).max(0);
                let mut room = length(&inner) - used;
                let mut at = start(room.max(0));
                if let Kind::Scroll(state) = &self.kind {
                    // Content may have become shorter since the last time.
                    let before = state.get();
                    let by = before.by.clamp(0, (self.content_h - inner.h).max(0));
                    // A list has other rows in view then, or can tell now whether
                    // the selected one is.
                    if before.by != by || before.view == 0 && inner.h > 0 {
                        store(|s| s.changed.set(true));
                    }
                    state.update_silently(|s| *s = Scrolled { by, view: inner.h });
                    at = -by;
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
            let lit = focus.hovered == Some(self.key);
            if lit && m.background.is_none() {
                c.round(self.rect, m.radius, theme.on_surface, LIGHT, None);
            }
            if let Some(color) = m.background {
                let color = if lit { mix(color, theme.on_surface, LIGHT) } else { color };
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
            let inner = self.inner();
            match &self.kind {
                Kind::Text(_) => {
                    let (style, color) = (&m.style, m.color.unwrap_or(theme.on_surface));
                    for (i, line) in self.lines.iter().enumerate() {
                        let y = inner.y + i as i32 * style.line;
                        let end = c.write(inner.x, y, line, style, color);
                        if m.strike {
                            // In the middle of small letters
                            c.fill(rect(inner.x, y + style.line * 9 / 16, end - inner.x, 1), color);
                        }
                    }
                }
                Kind::Field(f) => f.document.with(|d| f.draw(d, c, inner, m, focused, theme)),
                Kind::Image(image) => image.draw(c, inner),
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
        let (by, all) = match &self.kind {
            Kind::Scroll(state) => (state.get().by, self.content_h),
            Kind::Field(f) if f.many_lines => f.document.with(|d| (d.scroll.1, d.line_count() as i32 * d.line_height())),
            _ => (0, 0),
        };
        let view = self.inner().h;
        if all > view {
            let size = (view as i64 * view as i64 / all as i64).max(16) as i32;
            let y = (by as i64 * (self.rect.h - size) as i64 / (all - view) as i64) as i32;
            c.fill(rect(self.rect.x + self.rect.w - 4, self.rect.y + y.min(self.rect.h - size), 3, size), theme.outline_variant);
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
}

/// How much of the text's color what is under the pointer gets
const LIGHT: u32 = 20;

impl Field {
    fn draw(&self, d: &Document, c: &mut Canvas, inner: Rect, m: &Modifier, focused: bool, theme: &Theme) {
        let (style, high) = (&m.style, m.style.line + 2);
        // Room for the cursor at both ends
        let c = &mut c.clipped(rect(inner.x - 1, inner.y, inner.w + 2, inner.h));
        // A single line shows its beginning while it is not being edited.
        let (x, y) = if focused || self.many_lines { (inner.x - d.scroll.0, inner.y - d.scroll.1) } else { (inner.x, inner.y) };
        let (x, y) = if self.many_lines { (x, y) } else { (x, inner.y + (inner.h - high) / 2) };
        if d.text().is_empty() {
            c.write(x, y + 1, &self.hint, style, theme.on_surface_variant);
        }
        let color = m.color.unwrap_or(theme.on_surface);
        let chosen = d.selection();
        let first = ((inner.y - y) / high).max(0);
        for n in first..(first + inner.h / high + 2).min(d.line_count() as i32) {
            let (line, y) = (d.line(n as usize), y + n * high);
            let (from, to) = (chosen.start.max(line.start), chosen.end.min(line.end));
            if from <= to && !chosen.is_empty() && (focused || self.many_lines) {
                // A selected line end shows as a bit of room.
                let more = if chosen.end > line.end { 4 } else { 0 };
                let (from, to) = (d.x_of(from), d.x_of(to) + more);
                c.fill(rect(x + from, y, to - from, high), theme.secondary_container);
            }
            c.write(x, y + 1, &d.text()[line.clone()], style, color);
            if focused && (line.start..=line.end).contains(&d.cursor()) {
                c.fill(rect(x + d.x_of(d.cursor()) - 1, y + 1, 1, style.line), theme.primary);
            }
        }
    }
}

fn outline(c: &mut Canvas, r: Rect, radius: i32, color: u32) {
    if radius > 0 {
        c.round(r, radius, color, 255, Some(1));
    } else {
        c.frame(r, color);
    }
}

fn darker(color: u32) -> u32 {
    (color >> 1 & 0x7F7F7F) + (color >> 2 & 0x3F3F3F)
}

/// Break text into lines that fit into `width`, between words if possible. Each
/// has at least one character.
fn wrap(text: &str, style: &Style, width: i32) -> Vec<String> {
    let mut lines = vec![];
    'text: for mut rest in text.split('\n') {
        loop {
            let fits = style.fitting(rest, width);
            let Some(next) = rest[fits..].chars().next() else { break };
            let space = if next == ' ' { Some(fits) } else { rest[..fits].rfind(' ') };
            let (end, more) = match space {
                Some(at) if at > 0 => (at, at + 1),
                _ if fits > 0 => (fits, fits),
                _ => (next.len_utf8(), next.len_utf8()),
            };
            lines.push(rest[..end].into());
            rest = &rest[more..];
            if rest.is_empty() {
                continue 'text;
            }
        }
        lines.push(rest.into());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_breaks_by_width() {
        let style = Style::default();
        let w = |n: &str| style.width(n);
        let wrap = |t, width| wrap(t, &style, width);
        assert_eq!(wrap("um dois três", w("um dois")), ["um dois", "três"]);
        assert_eq!(wrap("ab\n\nabcdef", w("abcd")), ["ab", "", "abcd", "ef"]);
        assert_eq!(wrap("ab", 0), ["a", "b"]);
        let text = "Cada linha cabe, e nada se perde: Ávila, WAVE, ilimitado.";
        for width in w("ilimitado.")..w(text) {
            let lines = wrap(text, width);
            assert!(lines.iter().all(|l| w(l) <= width), "{width}");
            assert_eq!(lines.join(" "), text);
        }
    }
}
