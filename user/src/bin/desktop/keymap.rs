//! From keys to characters, for US and Brazilian ABNT2 keyboards.
use user::gui::{CTRL, SHIFT};

pub struct Keymap {
    abnt2: bool,
    caps: bool,
    /// An accent waiting for its letter
    dead: Option<char>,
}

const fn rows(text: &str) -> &[u8] {
    text.as_bytes()
}

/// Accents, and the letters they combine with
const ACCENTS: [(char, &str, &str); 5] = [
    ('´', "aeiouyAEIOUYcC", "áéíóúýÁÉÍÓÚÝçÇ"),
    ('`', "aeiouAEIOU", "àèìòùÀÈÌÒÙ"),
    ('^', "aeiouAEIOU", "âêîôûÂÊÎÔÛ"),
    ('~', "aonAON", "ãõñÃÕÑ"),
    ('¨', "aeiouyAEIOU", "äëïöüÿÄËÏÖÜ"),
];

enum Key {
    Char(char),
    Dead(char),
}

impl Keymap {
    pub fn new(name: &str) -> Self {
        Self { abnt2: name == "br", caps: false, dead: None }
    }

    /// The character a key press produces, if any.
    pub fn press(&mut self, code: u16, mods: u16, alt_gr: bool) -> Option<char> {
        if code == 0x3A {
            self.caps = !self.caps;
            return None;
        }
        let shift = mods & SHIFT != 0;
        let c = match self.look_up(code, shift, alt_gr)? {
            // Shortcuts use the plain letter.
            Key::Char(c) if mods & CTRL != 0 => return Some(c.to_ascii_lowercase()),
            Key::Char(c) => c,
            Key::Dead(accent) => {
                // Twice the same accent gives the accent itself.
                return match self.dead.replace(accent) {
                    Some(d) if d == accent => self.dead.take(),
                    _ => None,
                };
            }
        };
        let c = if self.caps && c.is_alphabetic() {
            if shift { c.to_lowercase().next()? } else { c.to_uppercase().next()? }
        } else {
            c
        };
        let Some(accent) = self.dead.take() else { return Some(c) };
        if c == ' ' {
            return Some(accent);
        }
        let (_, from, to) = ACCENTS.iter().find(|a| a.0 == accent)?;
        Some(from.chars().zip(to.chars()).find(|p| p.0 == c).map_or(c, |p| p.1))
    }

    fn look_up(&self, code: u16, shift: bool, alt_gr: bool) -> Option<Key> {
        let pick = |plain: char, shifted: char| Some(Key::Char(if shift { shifted } else { plain }));
        if self.abnt2 {
            if alt_gr {
                let c = match code {
                    0x02 => '¹', 0x03 => '²', 0x04 => '³', 0x05 => '£', 0x06 => '¢', 0x07 => '¬', 0x0D => '§',
                    0x10 => '/', 0x11 => '?', 0x12 => '°', 0x1A => 'ª', 0x1B => '[', 0x2B => ']', 0x2E => '¢',
                    _ => return None,
                };
                return Some(Key::Char(c));
            }
            match code {
                0x07 if shift => return Some(Key::Dead('¨')),
                0x1A => return Some(Key::Dead(if shift { '`' } else { '´' })),
                0x28 => return Some(Key::Dead(if shift { '^' } else { '~' })),
                0x29 => return pick('\'', '"'),
                0x1B => return pick('[', '{'),
                0x2B => return pick(']', '}'),
                0x27 => return pick('ç', 'Ç'),
                0x33 => return pick(',', '<'),
                0x34 => return pick('.', '>'),
                0x35 => return pick(';', ':'),
                0x73 => return pick('/', '?'),
                0x56 => return pick('\\', '|'),
                0x53 => return Some(Key::Char(',')),
                0x7E => return Some(Key::Char('.')),
                _ => {}
            }
        }
        let c = match code {
            0x02..=0x0D => (rows("1234567890-="), rows("!@#$%^&*()_+"), 0x02),
            0x10..=0x1B => (rows("qwertyuiop[]"), rows("QWERTYUIOP{}"), 0x10),
            0x1E..=0x29 => (rows("asdfghjkl;'`"), rows("ASDFGHJKL:\"~"), 0x1E),
            0x2B..=0x35 => (rows("\\zxcvbnm,./"), rows("|ZXCVBNM<>?"), 0x2B),
            0x47..=0x53 => (rows("789-456+1230."), rows("789-456+1230."), 0x47),
            0x39 => return Some(Key::Char(' ')),
            0x37 => return Some(Key::Char('*')),
            0xB5 => return Some(Key::Char('/')),
            0x56 => return pick('\\', '|'),
            0x1C | 0x9C => return Some(Key::Char('\n')),
            0x0F => return Some(Key::Char('\t')),
            _ => return None,
        };
        Some(Key::Char((if shift { c.1 } else { c.0 })[(code - c.2) as usize] as char))
    }
}
