//! Putting the picture together.
use super::{windows::TITLE_H, Desktop};
use user::ui::{color, rect, Canvas, Rect, CH};

/// # outline, . inside
const POINTER: [&str; 16] = [
    "#", "##", "#.#", "#..#", "#...#", "#....#", "#.....#", "#......#", "#.......#", "#........#", "#.....#####",
    "#..#..#", "#.# #..#", "##  #..#", "#    #..#", "     ##",
];

impl Desktop {
    pub fn pointer_area(&self) -> Rect {
        rect(self.pointer.0, self.pointer.1, 11, POINTER.len() as i32)
    }
    pub fn redraw(&mut self, r: Rect) {
        self.damage = self.damage.union(r.intersect(self.screen));
    }

    pub fn render(&mut self) {
        let area = core::mem::take(&mut self.damage);
        if area.is_empty() {
            return;
        }
        let mut back = core::mem::take(&mut self.back);
        let mut whole = Canvas::new(&mut back, self.screen.w, self.screen.h);
        let c = &mut whole.clipped(area);

        for y in area.y..area.y + area.h {
            // From a dark green at the top to a lighter one
            let t = (y * 64 / self.screen.h) as u32;
            c.fill(rect(area.x, y, area.w, 1), (0x12 + t / 3) << 16 | (0x3A + t) << 8 | (0x36 + t * 2 / 3));
        }
        for (i, w) in self.windows.iter().enumerate() {
            let (outer, top) = (w.outer(), i + 1 == self.windows.len());
            if outer.intersect(area).is_empty() {
                continue;
            }
            let (bar, ink) = if top { (color::ACCENT, 0xFFFFFF) } else { (color::PANEL, color::FAINT) };
            c.fill(rect(outer.x, outer.y, outer.w, TITLE_H), bar);
            c.frame(outer, if top { color::ACCENT } else { color::LINE });
            let close = w.close_button();
            let room = rect(outer.x + 10, outer.y, close.x - outer.x - 14, TITLE_H);
            c.clipped(room).text(room.x, room.y + (TITLE_H - CH) / 2, &w.title, ink);
            c.text(close.x + 8, close.y + (TITLE_H - CH) / 2, "×", ink);
            unsafe { c.copy(w.at, w.pixels as *const u32) };
        }

        self.draw_panel(c);
        self.draw_menu(c);

        for (dy, line) in POINTER.iter().enumerate() {
            for (dx, b) in line.bytes().enumerate() {
                let ink = match b {
                    b'#' => 0,
                    b'.' => 0xFFFFFF,
                    _ => continue,
                };
                c.fill(rect(self.pointer.0 + dx as i32, self.pointer.1 + dy as i32, 1, 1), ink);
            }
        }

        for y in area.y..area.y + area.h {
            let row = &back[(y * self.screen.w + area.x) as usize..][..area.w as usize];
            unsafe {
                let to = self.memory.add(y as usize * self.stride + area.x as usize);
                core::ptr::copy_nonoverlapping(row.as_ptr(), to, row.len());
            }
        }
        self.back = back;
    }
}
