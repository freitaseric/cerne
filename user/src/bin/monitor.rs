//! Shows memory and processes, and can end a process.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use user::ui::{color, key, rect, Event, Rect, Window, MONO};
use user::*;

entry!(main);

const W: i32 = 440;
const ROWS: usize = 18;
const ROW_H: i32 = 20;
const HEAD: i32 = 72;
const FOOT: i32 = 32;
const H: i32 = HEAD + ROWS as i32 * ROW_H + FOOT;
const END: Rect = rect(W - 110, H - FOOT + 4, 104, FOOT - 8);

struct Row {
    pid: u64,
    cycles: u64,
    kib: u64,
    name: String,
    /// Share of the CPU since the last look
    percent: u64,
}

fn tasks(before: &BTreeMap<u64, u64>) -> Vec<Row> {
    let text = read_text("/sys/tasks").unwrap_or_default();
    // pid parent weight Mcycles KiB state name
    let mut rows: Vec<Row> = text
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| f.get(i)?.parse().ok();
            Some(Row { pid: n(0)?, cycles: n(3)?, kib: n(4)?, name: (*f.get(6)?).into(), percent: 0 })
        })
        .collect();
    let used = |r: &Row| r.cycles - before.get(&r.pid).copied().unwrap_or(0).min(r.cycles);
    let total: u64 = rows.iter().map(used).sum::<u64>().max(1);
    rows.iter_mut().for_each(|r| r.percent = (used(r) * 100 + total / 2) / total);
    rows
}

/// (free, total) in KiB
fn memory() -> (u64, u64) {
    let text = read_text("/sys/memory").unwrap_or_default();
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.trim().split(' ').next()?.parse().ok()).unwrap_or(0);
    (get("free"), get("total"))
}

fn main(_: &str) -> i64 {
    let mut w = Window::open("Monitor", W, H).unwrap();
    let mut before = BTreeMap::new();
    let mut rows = tasks(&before);
    let (mut selected, mut top, mut next_look) = (0, 0usize, 0);
    let mut status = String::new();
    loop {
        if uptime_ms() >= next_look {
            let new = tasks(&before);
            before = new.iter().map(|r| (r.pid, r.cycles)).collect();
            rows = new;
            next_look = uptime_ms() + 1000;
        }
        top = top.min(rows.len().saturating_sub(ROWS));
        let mut c = w.canvas();
        c.fill(rect(0, 0, W, H), color::PAPER);
        let (free, total) = memory();
        let used = total - free;
        c.text(10, 8, &format!("Memory: {} of {} MiB in use", used / 1024, total / 1024), color::INK);
        c.frame(rect(10, 28, W - 20, 12), color::LINE);
        c.fill(rect(11, 29, ((W - 22) as u64 * used / total.max(1)) as i32, 10), color::ACCENT);
        c.write(10, 50, &format!("{:>5} {:>5} {:>8}  {}", "PID", "CPU", "MEMORY", "NAME"), &MONO, color::FAINT);
        for (i, r) in rows.iter().skip(top).take(ROWS).enumerate() {
            let y = HEAD + i as i32 * ROW_H;
            if r.pid == selected && selected != 0 {
                c.fill(rect(0, y, W, ROW_H), color::SELECTED);
            }
            let line = format!("{:>5} {:>4}% {:>5}KiB  {}", r.pid, r.percent, r.kib, r.name);
            c.write(10, y + 2, &line, &MONO, color::INK);
        }
        c.fill(rect(0, H - FOOT, W, FOOT), color::PANEL);
        c.button(END, "End process", false);
        c.text(10, H - FOOT + 8, &status, color::DANGER);
        w.present();

        let wait = next_look.saturating_sub(uptime_ms());
        let mut end = false;
        match w.event(wait) {
            Some(Event::Close) => return 0,
            Some(Event::Wheel { by: n, .. }) => top = top.saturating_add_signed(3 * n as isize),
            Some(Event::Key { code: key::DELETE, .. }) => end = true,
            Some(Event::Down { x, y }) => {
                let (x, y) = (x as i32, y as i32);
                end = END.contains(x, y);
                let row = (y - HEAD) / ROW_H;
                if y >= HEAD && row < ROWS as i32 {
                    selected = rows.get(top + row as usize).map_or(0, |r| r.pid);
                    status.clear();
                }
            }
            _ => {}
        }
        if end && selected != 0 {
            status = match kill(selected) {
                Ok(()) => format!("Ended {selected}"),
                Err(Errno::Denied) => "Part of the kernel".into(),
                Err(e) => format!("{e:?}"),
            };
            next_look = uptime_ms() + 100;
        }
    }
}
