//! Text being edited, with its cursor, selection and history.
use alloc::{string::{String, ToString}, vec, vec::Vec};
use abi::gui::{CTRL, SHIFT};
use canvas::{key, text_width, CH};
use core::ops::Range;

/// From one line to the next, where text is edited
pub(crate) const LINE_H: i32 = CH + 2;
/// Bytes of text kept for undoing
const HISTORY: usize = 4 << 20;

/// What can be done with the text that has the keyboard; see [`crate::edit`]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edit {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// `removed` at `at` was replaced by `inserted`.
#[derive(Clone)]
struct Change {
    at: usize,
    removed: String,
    inserted: String,
    /// Cursor and anchor
    before: (usize, usize),
}
impl Change {
    /// Make typing or deleting one after the other a single change, up to the
    /// end of a word. False if the two do not belong together.
    fn absorb(&mut self, next: &Change) -> bool {
        let (at, removed, inserted) = (next.at, &*next.removed, &*next.inserted);
        let new_word = self.inserted.ends_with(char::is_whitespace) && !inserted.starts_with(char::is_whitespace);
        let deleting = inserted.is_empty() && self.inserted.is_empty();
        if removed.is_empty() && !self.inserted.is_empty() && at == self.at + self.inserted.len() && !new_word {
            self.inserted.push_str(inserted);
        } else if deleting && at + removed.len() == self.at {
            self.removed.insert_str(0, removed);
            self.at = at;
        } else if deleting && at == self.at {
            self.removed.push_str(removed);
        } else {
            return false;
        }
        true
    }
}

/// The text of a `text_area`, which the application keeps in a state. Positions
/// are bytes, as in a `str`; those inside a character mean its beginning.
#[derive(Clone)]
pub struct Document {
    text: String,
    /// Where each line begins
    lines: Vec<usize>,
    cursor: usize,
    /// The other end of the selection
    anchor: usize,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// The last change may still grow.
    typing: bool,
    version: u64,
    /// Where Up and Down try to stay, whatever the lines on the way are like
    column: Option<i32>,
    /// How far it is scrolled, and the size of the part in view
    pub(crate) scroll: (i32, i32),
    view: (i32, i32),
    /// Scroll to the cursor at the next chance
    reveal: bool,
}

impl Default for Document {
    fn default() -> Self {
        Self::new("")
    }
}

impl Document {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let mut lines = vec![0];
        lines.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Self {
            text, lines, cursor: 0, anchor: 0, undo: Vec::new(), redo: Vec::new(), typing: false, version: 0,
            column: None, scroll: (0, 0), view: (0, 0), reveal: false,
        }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    /// Different after every change of the text, such as to tell whether it has
    /// been saved
    pub fn version(&self) -> u64 {
        self.version
    }
    /// The selected part; empty, and at the cursor, if there is none
    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }
    /// Select a part, such as one that `find` has returned, and show it.
    pub fn select(&mut self, part: Range<usize>) {
        self.move_to(part.start, false);
        self.move_to(part.end, true);
    }
    /// Line and column of the cursor, from 1
    pub fn position(&self) -> (usize, usize) {
        let line = self.line_of(self.cursor);
        (line + 1, self.text[self.lines[line]..self.cursor].chars().count() + 1)
    }
    /// The first place at or after `from` that says `what`, in capitals or not.
    /// Continues at the beginning after the end.
    pub fn find(&self, what: &str, from: usize) -> Option<Range<usize>> {
        let first = lower(what.chars().next()?);
        let from = self.boundary(from);
        let found = |(at, c): (usize, char)| {
            if lower(c) != first {
                return None;
            }
            let mut rest = self.text[at..].chars();
            let same = what.chars().all(|w| rest.next().is_some_and(|c| lower(c) == lower(w)));
            same.then(|| at..self.text.len() - rest.as_str().len())
        };
        let after = self.text[from..].char_indices().map(|(i, c)| (from + i, c));
        after.chain(self.text[..from].char_indices()).find_map(found)
    }
    /// Put `text` in the place of the selection.
    pub fn insert(&mut self, text: &str) {
        self.typing = false;
        self.change(self.selection(), text);
        self.typing = false;
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self) {
        let Some(c) = self.undo.pop() else { return };
        self.replace(c.at..c.at + c.inserted.len(), &c.removed);
        self.move_to(c.before.1, false);
        self.move_to(c.before.0, true);
        self.redo.push(c);
    }
    pub fn redo(&mut self) {
        let Some(c) = self.redo.pop() else { return };
        self.replace(c.at..c.at + c.removed.len(), &c.inserted);
        self.move_to(c.at + c.inserted.len(), false);
        self.undo.push(c);
    }

    /// The application may not have taken a change, or have a text of its own.
    // shortcut: this forgets the history; keep it if fields that correct what
    // is typed become common.
    pub(crate) fn sync(&mut self, value: &str) {
        if self.text == value {
            return;
        }
        // The cursor stays in front of what follows it, if that is still there.
        let after = &self.text[self.cursor..];
        let cursor = if value.ends_with(after) { value.len() - after.len() } else { self.cursor };
        let (version, view) = (self.version + 1, self.view);
        *self = Self { version, view, ..Self::new(value) };
        self.move_to(cursor, false);
    }

    /// Like typing: changes that follow each other are undone together.
    fn change(&mut self, part: Range<usize>, new: &str) {
        if part.is_empty() && new.is_empty() {
            return;
        }
        let goes_on = self.typing;
        let removed = self.text[part.clone()].to_string();
        let change = Change { at: part.start, removed, inserted: new.to_string(), before: (self.cursor, self.anchor) };
        self.replace(part, new);
        self.move_to(change.at + new.len(), false);
        self.typing = true;
        self.redo.clear();
        if goes_on && self.undo.last_mut().is_some_and(|last| last.absorb(&change)) {
            return;
        }
        self.undo.push(change);
        let mut size = 0;
        let fits = |c: &&Change| {
            size += c.removed.len() + c.inserted.len();
            size <= HISTORY
        };
        let kept = self.undo.iter().rev().take_while(fits).count().max(1);
        self.undo.drain(..self.undo.len() - kept);
    }
    /// Lines that stay as they are only move, so this is quick in a long text.
    fn replace(&mut self, part: Range<usize>, new: &str) {
        let first = self.line_of(part.start) + 1;
        let last = self.line_of(part.end) + 1;
        let added = new.match_indices('\n').map(|(i, _)| part.start + i + 1);
        let moved = first + added.clone().count();
        self.lines.splice(first..last, added);
        for line in &mut self.lines[moved..] {
            *line = *line + new.len() - part.len();
        }
        self.text.replace_range(part, new);
        self.version += 1;
    }

    // --- Moving

    pub(crate) fn move_to(&mut self, at: usize, select: bool) {
        self.cursor = self.boundary(at);
        if !select {
            self.anchor = self.cursor;
        }
        (self.typing, self.column, self.reveal) = (false, None, true);
    }
    fn boundary(&self, at: usize) -> usize {
        let at = at.min(self.text.len());
        (0..=at).rev().find(|&i| self.text.is_char_boundary(i)).unwrap_or(0)
    }
    fn line_of(&self, at: usize) -> usize {
        self.lines.partition_point(|&l| l <= at) - 1
    }
    pub(crate) fn line_count(&self) -> usize {
        self.lines.len()
    }
    /// Where a line is, without its end
    pub(crate) fn line(&self, n: usize) -> Range<usize> {
        self.lines[n]..self.lines.get(n + 1).map_or(self.text.len(), |next| next - 1)
    }
    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }
    fn left(&self, by_word: bool) -> usize {
        let before = &self.text[..self.cursor];
        if by_word {
            return before.trim_end_matches(|c| !is_word(c)).trim_end_matches(is_word).len();
        }
        before.char_indices().next_back().map_or(0, |(i, _)| i)
    }
    fn right(&self, by_word: bool) -> usize {
        let after = &self.text[self.cursor..];
        if by_word {
            return self.text.len() - after.trim_start_matches(|c| !is_word(c)).trim_start_matches(is_word).len();
        }
        self.cursor + after.chars().next().map_or(0, char::len_utf8)
    }
    fn move_lines(&mut self, by: isize, select: bool) {
        let x = self.column.unwrap_or_else(|| self.x_of(self.cursor));
        let to = match self.line_of(self.cursor).checked_add_signed(by) {
            None => 0,
            Some(line) if line >= self.lines.len() => self.text.len(),
            Some(line) => self.at_x(line, x),
        };
        self.move_to(to, select);
        self.column = Some(x);
    }
    /// Select the word at the cursor, or what is between two words.
    pub(crate) fn select_word(&mut self) {
        let line = self.line(self.line_of(self.cursor));
        let (before, after) = (&self.text[line.start..self.cursor], &self.text[self.cursor..line.end]);
        let kind = |c: char| (is_word(c), c.is_whitespace());
        let sides = [after.chars().next(), before.chars().next_back()];
        // A click on the right half of its last letter means the word, too.
        let word = sides.into_iter().flatten().find(|&c| is_word(c));
        let Some(here) = word.or(sides[0]).or(sides[1]).map(kind) else { return };
        let start = line.start + before.trim_end_matches(|c| kind(c) == here).len();
        let end = line.end - after.trim_start_matches(|c| kind(c) == here).len();
        self.select(start..end);
    }

    /// Edit or move with a key. False if it means nothing here.
    pub(crate) fn key(&mut self, code: u16, ch: Option<char>, mods: u16, many_lines: bool) -> bool {
        let (select, ctrl) = (mods & SHIFT != 0, mods & CTRL != 0);
        let chosen = self.selection();
        let leave = !chosen.is_empty() && !select && !ctrl;
        let page = (self.view.1 / LINE_H - 1).max(1) as isize;
        let line = self.line(self.line_of(self.cursor));
        match (code, ch) {
            (key::LEFT, _) => self.move_to(if leave { chosen.start } else { self.left(ctrl) }, select),
            (key::RIGHT, _) => self.move_to(if leave { chosen.end } else { self.right(ctrl) }, select),
            (key::HOME, _) => self.move_to(if ctrl { 0 } else { line.start }, select),
            (key::END, _) => self.move_to(if ctrl { self.text.len() } else { line.end }, select),
            (key::UP, _) if many_lines => self.move_lines(-1, select),
            (key::DOWN, _) if many_lines => self.move_lines(1, select),
            (key::PAGE_UP, _) if many_lines => self.move_lines(-page, select),
            (key::PAGE_DOWN, _) if many_lines => self.move_lines(page, select),
            (key::BACKSPACE, _) if chosen.is_empty() => self.change(self.left(ctrl)..self.cursor, ""),
            (key::DELETE, _) if chosen.is_empty() => self.change(self.cursor..self.right(ctrl), ""),
            (key::BACKSPACE | key::DELETE, _) => self.change(chosen, ""),
            (_, Some('\n')) if many_lines => self.change(chosen, "\n"),
            (_, Some('\t')) if many_lines => {
                let start = self.lines[self.line_of(chosen.start)];
                let column = self.text[start..chosen.start].chars().count();
                self.change(chosen, &"    "[column % 4..]);
            }
            (_, Some(c)) if !ctrl && !c.is_control() => self.change(chosen, c.encode_utf8(&mut [0; 4])),
            _ => return false,
        }
        true
    }

    // --- Where things are on the screen

    /// How far a position is from the beginning of its line
    pub(crate) fn x_of(&self, at: usize) -> i32 {
        self.text[self.lines[self.line_of(at)]..at].chars().fold(0, |x, c| x + width(x, c))
    }
    /// The position closest to `x` in a line
    fn at_x(&self, line: usize, x: i32) -> usize {
        let (part, mut left) = (self.line(line), 0);
        for (i, c) in self.text[part.clone()].char_indices() {
            let w = width(left, c);
            // The right half of a character means the place after it.
            if x < left + (w + 1) / 2 {
                return part.start + i;
            }
            left += w;
        }
        part.end
    }
    /// The position at a point of the part in view
    pub(crate) fn at_point(&self, x: i32, y: i32) -> usize {
        let line = ((y + self.scroll.1) / LINE_H).clamp(0, self.lines.len() as i32 - 1);
        self.at_x(line as usize, x + self.scroll.0)
    }
    /// Keep the cursor in view if it has moved, and the end of the text at the
    /// end of the view.
    pub(crate) fn lay_out(&mut self, view: (i32, i32), many_lines: bool) {
        let (w, h) = view;
        let y = self.line_of(self.cursor) as i32 * LINE_H;
        // A window that gets smaller must not hide the cursor either.
        self.reveal |= view != self.view && (0..self.view.1).contains(&(y - self.scroll.1));
        self.view = view;
        if core::mem::take(&mut self.reveal) {
            let x = self.x_of(self.cursor);
            self.scroll.0 = self.scroll.0.max(x + 2 - w).min(x);
            self.scroll.1 = self.scroll.1.max(y + LINE_H - h).min(y);
        }
        if !many_lines {
            self.scroll.0 = self.scroll.0.min(self.x_of(self.text.len()) + 2 - w);
        }
        self.scroll.0 = self.scroll.0.max(0);
        self.scroll.1 = self.scroll.1.min(self.lines.len() as i32 * LINE_H - h).max(0);
    }
}

/// The room that `c` takes at `x` of a line: tabs go to the next stop.
pub(crate) fn width(x: i32, c: char) -> i32 {
    if c == '\t' {
        let stop = 4 * text_width(" ");
        return stop - x % stop;
    }
    text_width(c.encode_utf8(&mut [0; 4]))
}
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
pub(crate) fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

impl crate::Saved for Document {
    fn save(&self, out: &mut Vec<u8>) {
        self.text.save(out);
    }
    fn load(from: &mut &[u8]) -> Option<Self> {
        String::load(from).map(Self::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines kept up to date are those of a text that is read anew.
    #[test]
    fn lines_follow_every_change() {
        const START: &str = "um\ndois\n\ntrês\n";
        let mut d = Document::new(START);
        let mut seed = 7u32;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % n
        };
        for _ in 0..3000 {
            let (a, length) = (random(d.text.len() + 1), random(9));
            d.select(a..a + length);
            match random(6) {
                0 => d.undo(),
                1 => d.redo(),
                _ => d.insert(["", "x", "\n", "a\nçb\n", "\n\n", "palavra"][random(6)]),
            }
            assert_eq!(d.lines, Document::new(d.text()).lines, "{:?}", d.text);
            assert!(d.text.is_char_boundary(d.cursor) && d.text.is_char_boundary(d.anchor));
        }
        while d.can_undo() {
            d.undo();
        }
        assert_eq!(d.text, START);
    }

    #[test]
    fn history_has_a_limit() {
        let mut d = Document::default();
        for _ in 0..12 {
            d.select(0..d.text.len());
            d.insert(&"x".repeat(1 << 20));
        }
        assert!(d.undo.len() < 5 && d.can_undo());
    }

    #[test]
    fn a_narrow_field_keeps_the_cursor_in_view() {
        let w = |n: &str| text_width(n);
        let mut d = Document::new("çbcdef");
        d.move_to(5, false); // after the "d", and three characters fit before it
        d.lay_out((w("bcd") + 2, CH), false);
        assert_eq!(d.scroll.0, w("ç"));
        d.move_to(2, false);
        d.lay_out((w("bcd") + 2, CH), false);
        assert_eq!(d.scroll.0, w("ç"));
        d.move_to(0, false);
        d.lay_out((w("bcd") + 2, CH), false);
        assert_eq!(d.scroll.0, 0);
        d.lay_out((0, 0), false); // no room at all
    }
}
