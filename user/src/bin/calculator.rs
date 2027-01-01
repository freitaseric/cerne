//! A calculator with four operations, worked from left to right.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::{format, string::String};
use user::ui::{color, key, rect, Event, Rect, Window, CW};
use user::*;

entry!(main);

const KEYS: [[&str; 4]; 5] =
    [["C", "<", "%", "/"], ["7", "8", "9", "*"], ["4", "5", "6", "-"], ["1", "2", "3", "+"], ["±", "0", ".", "="]];
const CELL: i32 = 52;
const HEAD: i32 = 56;
const MAX_DIGITS: usize = 15;

struct Calculator {
    /// What is being typed; empty right after an operation
    entry: String,
    value: f64,
    pending: Option<char>,
    error: bool,
}

/// Round away the noise of binary fractions: 0.1 + 0.2 shows as 0.3.
fn show(v: f64) -> String {
    if v != 0.0 && !(1e-6..1e15).contains(&v.abs()) {
        return format!("{v:.9e}");
    }
    let whole = format!("{:.0}", v.abs()).len();
    let text = format!("{v:.*}", MAX_DIGITS.saturating_sub(whole).min(12));
    if !text.contains('.') {
        return text;
    }
    match text.trim_end_matches('0').trim_end_matches('.') {
        "-0" => "0".into(),
        t => t.into(),
    }
}

impl Calculator {
    fn new() -> Self {
        Self { entry: String::new(), value: 0.0, pending: None, error: false }
    }
    fn display(&self) -> String {
        match () {
            _ if self.error => "Error".into(),
            _ if self.entry.is_empty() => show(self.value),
            _ => self.entry.clone(),
        }
    }
    fn press(&mut self, k: char) {
        if self.error && k != 'C' {
            return;
        }
        match k {
            'C' => *self = Self::new(),
            '0'..='9' if self.entry.chars().filter(char::is_ascii_digit).count() < MAX_DIGITS => {
                if self.entry == "0" {
                    self.entry.clear();
                }
                self.entry.push(k);
            }
            '.' if !self.entry.contains('.') => {
                if self.entry.is_empty() {
                    self.entry.push('0');
                }
                self.entry.push('.');
            }
            '<' => drop(self.entry.pop()),
            '±' if self.entry.is_empty() => self.value = -self.value,
            '±' => match self.entry.strip_prefix('-') {
                Some(rest) => self.entry = rest.into(),
                None => self.entry.insert(0, '-'),
            },
            '%' => {
                let v = self.entry.parse().unwrap_or(self.value) / 100.0;
                self.entry.clear();
                // "200 + 10 %" means 10 % of 200.
                let v = if matches!(self.pending, Some('+' | '-')) { self.value * v } else { v };
                self.entry = format!("{v}");
            }
            '+' | '-' | '*' | '/' | '=' => {
                if let Ok(v) = self.entry.parse::<f64>() {
                    self.value = match self.pending {
                        Some('+') => self.value + v,
                        Some('-') => self.value - v,
                        Some('*') => self.value * v,
                        Some('/') => self.value / v,
                        _ => v,
                    };
                    self.error = !self.value.is_finite();
                }
                self.entry.clear();
                self.pending = Some(k).filter(|&k| k != '=');
            }
            _ => {}
        }
    }
}

fn cell(row: usize, column: usize) -> Rect {
    rect(column as i32 * CELL + 4, HEAD + row as i32 * CELL + 4, CELL - 6, CELL - 6)
}

fn main(_: &str) -> i64 {
    let (width, height) = (4 * CELL + 4, HEAD + 5 * CELL + 4);
    let mut w = Window::open("Calculator", width, height).unwrap();
    let mut calc = Calculator::new();
    let mut down = None;
    loop {
        let mut c = w.canvas();
        c.fill(rect(0, 0, width, height), color::PAPER);
        let text = calc.display();
        c.text(width - 12 - text.chars().count() as i32 * CW, 20, &text, color::INK);
        if let Some(op) = calc.pending {
            c.glyph(10, 20, op, color::FAINT);
        }
        for (r, row) in KEYS.iter().enumerate() {
            for (k, label) in row.iter().enumerate() {
                c.button(cell(r, k), label, down == Some((r, k)));
            }
        }
        w.present();
        match w.event(FOREVER) {
            Some(Event::Close) => return 0,
            Some(Event::Down { x, y }) => {
                down = (0..20).map(|i| (i / 4, i % 4)).find(|&(r, k)| cell(r, k).contains(x as i32, y as i32));
                if let Some((r, k)) = down {
                    calc.press(KEYS[r][k].chars().next().unwrap());
                }
            }
            Some(Event::Up { .. }) => down = None,
            Some(Event::Key { code, ch, .. }) => match (code, ch) {
                (key::BACKSPACE, _) => calc.press('<'),
                (key::ESC | key::DELETE, _) => calc.press('C'),
                (_, Some('\n')) => calc.press('='),
                (_, Some(',')) => calc.press('.'),
                (_, Some(c)) => calc.press(c.to_ascii_uppercase()),
                _ => {}
            },
            _ => {}
        }
    }
}
