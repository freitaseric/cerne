//! Menus and keyboard shortcuts.
use crate::document::lower;
use crate::layout::Kind;
use crate::state::{store, Handler};
use crate::{Align, Modifier, Ui};
use abi::gui::{ALT, CTRL, SHIFT};
use alloc::{format, rc::Rc, string::String, vec::Vec};
use canvas::{key, text_width, CH};
use core::panic::Location;

pub(crate) struct Item {
    pub label: String,
    /// As the application wrote it, which is also how it is shown
    pub shortcut: String,
    /// None if it cannot be chosen now
    pub action: Option<Handler>,
}

/// The items of a menu under construction
#[derive(Default)]
pub struct Menu {
    /// None is a line between items.
    pub(crate) items: Vec<Option<Item>>,
}

impl Menu {
    /// `shortcut` is a key such as "Ctrl+S", or empty; see `Ui::shortcut`.
    pub fn item(&mut self, label: impl Into<String>, shortcut: &str, action: impl Fn() + 'static) {
        self.items.push(Some(Item { label: label.into(), shortcut: shortcut.into(), action: Some(Rc::new(action)) }));
    }
    /// An item that cannot be chosen now
    pub fn disabled_item(&mut self, label: impl Into<String>, shortcut: &str) {
        self.items.push(Some(Item { label: label.into(), shortcut: shortcut.into(), action: None }));
    }
    /// A line between groups of items
    pub fn separator(&mut self) {
        self.items.push(None);
    }
}

/// All menus in the form that `gui::MENU` wants. Items are numbered from 1, and
/// so are lines and items that cannot be chosen, to keep the others' numbers.
pub(crate) fn describe(menus: &[(String, Menu)]) -> String {
    let plain = |s: &str| s.replace(char::is_control, " ");
    let (mut out, mut id) = (String::new(), 0);
    for (title, menu) in menus {
        out += &format!("{}\n", plain(title));
        for item in &menu.items {
            id += 1;
            let Some(i) = item else {
                out += "\t-\n";
                continue;
            };
            out += &format!("\t{}\t{}", if i.action.is_some() { id } else { 0 }, plain(&i.label));
            if !i.shortcut.is_empty() {
                out += &format!("\t{}", plain(&i.shortcut));
            }
            out.push('\n');
        }
    }
    out
}
/// What the item with this number does
pub(crate) fn action(menus: &[(String, Menu)], id: u16) -> Option<Handler> {
    let mut all = menus.iter().flat_map(|m| &m.1.items);
    all.nth((id as usize).checked_sub(1)?)?.as_ref()?.action.clone()
}

/// A key with Ctrl, Shift and Alt
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Shortcut {
    pub code: u16,
    /// For keys that are known by what they write
    pub ch: Option<char>,
    pub mods: u16,
}
impl Shortcut {
    /// Such as "Ctrl+Shift+S", "F2", "Del" or "+"
    pub fn parse(text: &str) -> Option<Self> {
        let (mut name, mut mods) = (text, 0);
        while let Some((rest, bit)) = [("Ctrl+", CTRL), ("Shift+", SHIFT), ("Alt+", ALT)]
            .into_iter().find_map(|(prefix, bit)| Some((name.strip_prefix(prefix)?, bit)))
        {
            (name, mods) = (rest, mods | bit);
        }
        let code = match name {
            "Enter" => key::ENTER,
            "Esc" => key::ESC,
            "Backspace" => key::BACKSPACE,
            "Del" => key::DELETE,
            "Left" => key::LEFT,
            "Right" => key::RIGHT,
            "Up" => key::UP,
            "Down" => key::DOWN,
            "Home" => key::HOME,
            "End" => key::END,
            "PageUp" => key::PAGE_UP,
            "PageDown" => key::PAGE_DOWN,
            "Space" => return Some(Self { code: 0, ch: Some(' '), mods }),
            _ => {
                if let Some(n @ 1..=12) = name.strip_prefix('F').and_then(|n| n.parse().ok()) {
                    return Some(Self { code: function_key(n), ch: None, mods });
                }
                let mut chars = name.chars();
                let c = chars.next().filter(|_| chars.next().is_none())?;
                return Some(Self { code: 0, ch: Some(lower(c)), mods });
            }
        };
        Some(Self { code, ch: None, mods })
    }
    pub fn matches(&self, code: u16, ch: Option<char>, mods: u16) -> bool {
        match self.ch {
            // Which signs need Shift depends on the keyboard.
            Some(c) => {
                let all = if c.is_alphabetic() { CTRL | ALT | SHIFT } else { CTRL | ALT };
                ch.map(lower) == Some(c) && (mods ^ self.mods) & all == 0
            }
            // There is another Enter among the numbers.
            None => (code == self.code || self.code == key::ENTER && ch == Some('\n')) && mods == self.mods,
        }
    }
}
/// The code of F1 to F12
pub(crate) fn function_key(n: u16) -> u16 {
    if n <= 10 { 0x3A + n } else { 0x57 + n - 11 }
}

/// A context menu that is open
pub(crate) struct Popup {
    pub at: (i32, i32),
    pub menu: Menu,
}
pub(crate) fn close_popup() -> Option<Popup> {
    store(|s| {
        s.changed.set(true);
        s.popup.borrow_mut().take()
    })
}

impl Ui<'_> {
    /// A menu of the application. The system shows all of them together, in the
    /// order of these calls. They can be anywhere, and are left out when not
    /// called. The items' shortcuts work as those of `shortcut` do.
    pub fn menu(&mut self, title: impl Into<String>, items: impl FnOnce(&mut Menu)) {
        let mut menu = Menu::default();
        items(&mut menu);
        for item in menu.items.iter().flatten() {
            if let (Some(action), false) = (&item.action, item.shortcut.is_empty()) {
                self.add_shortcut(&item.shortcut, action.clone());
            }
        }
        self.declared.menus.push((title.into(), menu));
    }
    /// Do something when a key is pressed: `"Ctrl+S"`, `"Shift+Del"`, `"F2"`,
    /// `"7"`. Text that is being edited gets the keys it knows first, and
    /// nothing gets past a dialog.
    pub fn shortcut(&mut self, keys: &str, action: impl Fn() + 'static) {
        self.add_shortcut(keys, Rc::new(action));
    }
    fn add_shortcut(&mut self, keys: &str, action: Handler) {
        let shortcut = Shortcut::parse(keys);
        debug_assert!(shortcut.is_some(), "{keys:?} is not a key");
        self.declared.shortcuts.extend(shortcut.map(|s| (s, action)));
    }

    /// The open context menu, over everything else
    pub(crate) fn popup(&mut self, popup: &Popup) {
        let t = self.theme;
        let wide = |i: &Item| text_width(&i.label) + text_width(&i.shortcut) + 56;
        let width = popup.menu.items.iter().flatten().map(wide).max().unwrap_or(0).max(160);
        let key = self.place(Location::caller());
        let children = self.inside(key, |ui| {
            let m = Modifier::new().width(width).padding_xy(0, 6).background(t.surface_container);
            let m = m.border(t.outline_variant).radius(t.radius / 2).elevation(6).on_pointer(|_, _, _, _| {});
            ui.scroll_column(m, |ui| {
                for item in &popup.menu.items {
                    let row = Modifier::new().fill_width().padding_xy(12, 5).align(Align::Center);
                    let Some(item) = item else {
                        ui.column(Modifier::new().fill_width().padding_xy(0, 5), |ui| ui.divider());
                        continue;
                    };
                    let (row, ink) = match item.action.clone() {
                        Some(action) => (row.on_click(move || {
                            close_popup();
                            action();
                        }), t.on_surface),
                        None => (row, mix_half(t.on_surface_variant, t.surface_container)),
                    };
                    ui.row(row.height(CH + 10), |ui| {
                        ui.text_with(Modifier::new().color(ink), &*item.label);
                        ui.spacer();
                        ui.text_with(Modifier::new().color(mix_half(ink, t.surface_container)), &*item.shortcut);
                    });
                }
            });
        });
        let mut m = Modifier::new().fill().on_click(|| drop(close_popup()));
        m.modal = true;
        self.add(key, m, Kind::Popup(popup.at), children);
    }
}
fn mix_half(a: u32, b: u32) -> u32 {
    canvas::mix(a, b, 110)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_read_and_recognized() {
        let s = |t| Shortcut::parse(t).unwrap();
        assert!(s("Ctrl+S").matches(0x1F, Some('s'), CTRL));
        assert!(!s("Ctrl+S").matches(0x1F, Some('s'), CTRL | SHIFT));
        assert!(!s("Ctrl+S").matches(0x1F, Some('s'), 0));
        assert!(s("Ctrl+Shift+S").matches(0x1F, Some('S'), CTRL | SHIFT));
        assert!(s("Ctrl++").matches(0x0D, Some('+'), CTRL | SHIFT));
        assert!(s("%").matches(0x06, Some('%'), SHIFT));
        assert!(s("F2").matches(0x3C, None, 0) && s("F11").matches(0x57, None, 0));
        assert!(s("Enter").matches(0x9C, Some('\n'), 0));
        assert!(!s("Del").matches(key::DELETE, None, SHIFT));
        for bad in ["", "Ctrl+", "Ctrl+Save", "F13"] {
            assert_eq!(Shortcut::parse(bad), None);
        }
    }
}
