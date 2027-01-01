//! The protocol between the desktop, known as "desktop", and its programs.
pub const SERVER: &str = "desktop";
/// args: width, height. data: title. handles: pixel memory, one u32 per
/// pixel without padding; writing end of a pipe for events.
/// Answer: args[0] = window id.
pub const OPEN: u32 = 1;
/// args: id. The window's pixels have changed.
pub const PRESENT: u32 = 2;
/// args: id. data: new title.
pub const TITLE: u32 = 3;
/// args: id
pub const CLOSE: u32 = 4;
pub const MAX_WIDTH: u64 = 2048;
pub const MAX_HEIGHT: u64 = 2048;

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
            _ => return None,
        })
    }
}
