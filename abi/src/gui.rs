//! The protocol between the desktop, known as "desktop", and its programs.
pub const SERVER: &str = "desktop";
/// args: width, height, options (see below). data: title. handles: pixel
/// memory, one u32 per pixel without padding; writing end of a pipe for events.
/// Answer: args[0] = window id.
pub const OPEN: u32 = 1;
/// args: id. The window's pixels have changed.
pub const PRESENT: u32 = 2;
/// args: id. data: new title.
pub const TITLE: u32 = 3;
/// args: id
pub const CLOSE: u32 = 4;
/// args: id, width, height. handles: pixel memory of that size, as for `OPEN`,
/// with the new picture already in it. The answer to `Event::Resize`, which is
/// sent again only after this, with the latest size. Until then, the old pixels
/// stay in use. `Invalid` for windows without `RESIZABLE`.
pub const RESIZE: u32 = 5;
/// args: id, one of `shape`: the pointer's looks over this window.
pub const POINTER: u32 = 6;
/// args: id. data: text, which replaces what was in the clipboard. `Denied`
/// if the keyboard belongs to another program.
pub const COPY: u32 = 7;
/// args: id. Answer: data = the clipboard's text, up to `MAX_MESSAGE` bytes.
/// `Denied` as for `COPY`.
pub const PASTE: u32 = 8;
/// args: id. data: the window's menus, which replace earlier ones. One line for
/// each menu, with its title, followed by those of its items, which begin with a
/// tab: a number, a label and maybe a shortcut, with tabs between them. The
/// shortcut is only shown; the program gets its keys as usual. Items with the
/// number 0 cannot be chosen; for others, the program gets `Event::Menu`. A line
/// with a tab and `-` separates items. Every program has a menu with its name
/// already, for closing windows and quitting.
/// ```text
/// File
/// <tab>1<tab>Open...<tab>Ctrl+O
/// <tab>-
/// <tab>2<tab>Quit
/// ```
/// `TooBig` beyond `MAX_MENUS` bytes. `Invalid`, and the earlier menus stay, if
/// it is not UTF-8, has other control characters, empty titles or labels, an
/// item without a title above it, or a number that is not one up to 65535.
/// Menus for which the bar has no room are not shown.
pub const MENU: u32 = 9;
/// data: title, newline, text. Programs without a window can notify, too.
pub const NOTIFY: u32 = 10;
/// args: id. The program has read an `Event::Hover` and is ready for the next.
pub const NEXT_HOVER: u32 = 11;

pub const MAX_WIDTH: u64 = 2048;
pub const MAX_HEIGHT: u64 = 2048;
/// Longest title, in bytes
pub const MAX_TITLE: usize = 256;
/// Most bytes for `MENU`
pub const MAX_MENUS: usize = 8 << 10;

// Options for `OPEN`, to be combined with |. None of them: a window of fixed
// size with a title bar. `Invalid` if the desktop does not know one, or if the
// window is smaller than its smallest size.
/// The program answers `Event::Resize`.
pub const RESIZABLE: u64 = 1;
pub const NO_TITLE_BAR: u64 = 2;
/// The program wants `Event::Hover`.
pub const HOVER: u64 = 4;
/// The smallest size that a resizable window can get: bits 16 to 31 hold the
/// width, 32 to 47 the height.
pub const fn min_size(w: u16, h: u16) -> u64 {
    (w as u64) << 16 | (h as u64) << 32
}

/// What the pointer can look like
pub mod shape {
    pub const ARROW: u64 = 0;
    pub const TEXT: u64 = 1;
    pub const HAND: u64 = 2;
    /// Left and right
    pub const RESIZE_X: u64 = 3;
    /// Up and down
    pub const RESIZE_Y: u64 = 4;
    /// From the top left to the bottom right
    pub const RESIZE_DOWN: u64 = 5;
    /// From the bottom left to the top right
    pub const RESIZE_UP: u64 = 6;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// `ch` is the text the key produces, if any.
    Key { code: u16, ch: Option<char>, mods: u16 },
    /// Position inside the window; negative or beyond it while dragging
    Down { x: i16, y: i16 },
    /// Motion while the button is held
    Drag { x: i16, y: i16 },
    Up { x: i16, y: i16 },
    /// Down is positive.
    Wheel { by: i16, x: i16, y: i16 },
    /// The user wants the window closed.
    Close,
    /// The window got or lost the keyboard.
    Focus(bool),
    /// The user wants the window to have this size; see `RESIZE`.
    Resize { w: u16, h: u16 },
    /// Motion without a button, for windows opened with `HOVER`. At (-1, -1),
    /// the pointer has left the window. The next one, always with the latest
    /// position, comes after `NEXT_HOVER`, so motion never fills the pipe.
    Hover { x: i16, y: i16 },
    /// The right button was pressed.
    RightDown { x: i16, y: i16 },
    /// An item of the program's menus was chosen.
    Menu(u16),
    /// Settings of the system, such as the theme, have changed.
    SettingsChanged,
}
pub const SHIFT: u16 = 1;
pub const CTRL: u16 = 2;
pub const ALT: u16 = 4;

pub const EVENT_SIZE: usize = 12;
impl Event {
    pub fn to_bytes(self) -> [u8; EVENT_SIZE] {
        let (kind, a, b, c) = match self {
            Event::Key { code, ch, mods } => (1, code, mods, ch.map_or(0, |c| c as u32)),
            Event::Down { x, y } => (2, x as u16, y as u16, 0),
            Event::Drag { x, y } => (3, x as u16, y as u16, 0),
            Event::Up { x, y } => (4, x as u16, y as u16, 0),
            Event::Wheel { by, x, y } => (5, by as u16, x as u16, y as u16 as u32),
            Event::Close => (6, 0, 0, 0),
            Event::Focus(on) => (7, on as u16, 0, 0),
            Event::Resize { w, h } => (8, w, h, 0),
            Event::Hover { x, y } => (9, x as u16, y as u16, 0),
            Event::RightDown { x, y } => (10, x as u16, y as u16, 0),
            Event::Menu(id) => (11, id, 0, 0),
            Event::SettingsChanged => (12, 0, 0, 0),
        };
        let mut r = [0; EVENT_SIZE];
        r[0] = kind;
        r[2..4].copy_from_slice(&a.to_le_bytes());
        r[4..6].copy_from_slice(&b.to_le_bytes());
        r[8..12].copy_from_slice(&c.to_le_bytes());
        r
    }
    pub fn from_bytes(r: [u8; EVENT_SIZE]) -> Option<Self> {
        let (a, b) = (u16::from_le_bytes([r[2], r[3]]), u16::from_le_bytes([r[4], r[5]]));
        let c = u32::from_le_bytes([r[8], r[9], r[10], r[11]]);
        let (x, y) = (a as i16, b as i16);
        Some(match r[0] {
            1 => Event::Key { code: a, ch: char::from_u32(c).filter(|&c| c != '\0'), mods: b },
            2 => Event::Down { x, y },
            3 => Event::Drag { x, y },
            4 => Event::Up { x, y },
            5 => Event::Wheel { by: x, x: y, y: c as i16 },
            6 => Event::Close,
            7 => Event::Focus(a != 0),
            8 => Event::Resize { w: a, h: b },
            9 => Event::Hover { x, y },
            10 => Event::RightDown { x, y },
            11 => Event::Menu(a),
            12 => Event::SettingsChanged,
            _ => return None,
        })
    }
}
