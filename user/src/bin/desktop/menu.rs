//! The menu with everything that is installed.
use super::Desktop;
use alloc::{format, string::String, vec, vec::Vec};
use user::ui::{color, rect, text_width, Canvas, Rect, CH};
use user::*;

/// The button that opens the menu
pub const MENU: &str = "Apps";
const MENU_W: i32 = 260;
pub const MENU_ROW: i32 = 28;
const MENU_MAX: usize = 20;

/// The installer, and what it has installed in /disk/apps
fn installed_apps() -> Vec<(String, String)> {
    let mut all = vec![("Installer".into(), "/bin/installer".into())];
    for (id, is_dir, _) in list_dir("/disk/apps").unwrap_or_default() {
        // An application without manifest was not installed completely.
        let Ok(manifest) = read_text(&format!("/disk/apps/{id}/manifest")) else { continue };
        let name = manifest.lines().find_map(|l| l.strip_prefix("name = ")).unwrap_or(&id);
        let hidden = manifest.lines().any(|l| l == "menu = no");
        if is_dir && !hidden && all.len() < MENU_MAX {
            let slot = manifest.lines().find_map(|l| l.strip_prefix("slot = ")).unwrap_or("a");
            all.push((name.into(), format!("/disk/apps/{id}/{slot}/{id}")));
        }
    }
    all
}

impl Desktop {
    pub fn menu_button(&self) -> Rect {
        let last = self.app_buttons().last().unwrap().0;
        rect(last.x + last.w + 16, last.y, text_width(MENU) + 20, last.h)
    }
    pub fn menu_area(&self) -> Rect {
        let h = self.menu.as_ref().map_or(0, |m| m.len() as i32 * MENU_ROW);
        rect(self.menu_button().x, self.panel().y - h, MENU_W, h)
    }

    pub fn open_menu(&mut self) {
        self.menu = Some(installed_apps());
        self.redraw(self.menu_area());
    }
    /// Returns the entries it had, if it was open.
    pub fn close_menu(&mut self) -> Option<Vec<(String, String)>> {
        self.redraw(self.menu_area());
        self.menu.take()
    }
    /// Any click closes the menu. True if the click was meant for it.
    pub fn menu_click(&mut self, x: i32, y: i32) -> bool {
        let area = self.menu_area();
        let Some(menu) = self.close_menu() else { return false };
        if area.contains(x, y) {
            if let Some((_, program)) = menu.get(((y - area.y) / MENU_ROW) as usize) {
                self.start(program);
            }
            return true;
        }
        self.menu_button().contains(x, y)
    }

    pub fn draw_menu(&self, c: &mut Canvas) {
        let Some(menu) = &self.menu else { return };
        let area = self.menu_area();
        c.fill(area, color::PAPER);
        c.frame(area, color::LINE);
        for (i, (name, _)) in menu.iter().enumerate() {
            let y = area.y + i as i32 * MENU_ROW;
            let row = rect(area.x + 12, y, area.w - 24, MENU_ROW);
            c.clipped(row).text(row.x, y + (MENU_ROW - CH) / 2, name, color::INK);
        }
    }
}
