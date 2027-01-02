//! Where a mouse puts what in its reports, according to its report descriptor.
use alloc::{vec, vec::Vec};

/// Bits in a report. None, if the size is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Field {
    at: u32,
    size: u32,
}

impl Field {
    /// Its value as a signed number; 0 if the report is too short
    fn read(self, report: &[u8]) -> i32 {
        if self.size == 0 || (self.at + self.size) as usize > report.len() * 8 {
            return 0;
        }
        let bit = |i: u32| (report[i as usize / 8] >> (i % 8) & 1) as i64;
        let value = (0..self.size).fold(0, |v, i| v | bit(self.at + i) << i);
        (value << (64 - self.size) >> (64 - self.size)) as i32
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Layout {
    /// The first byte of such a report, unless it is 0
    id: u8,
    x: Field,
    y: Field,
    wheel: Field,
    buttons: [Field; 3],
    bits: u32,
}

/// What a report of a mouse says. The wheel is positive away from the user.
#[derive(Debug, Default, PartialEq)]
pub struct Motion {
    pub x: i32,
    pub y: i32,
    pub wheel: i32,
    pub buttons: u8,
}

const X: u32 = 0x1_0030;
const Y: u32 = 0x1_0031;
const WHEEL: u32 = 0x1_0038;
const FIRST_BUTTON: u32 = 0x9_0001;
const LAST_BUTTON: u32 = 0x9_0003;
const POINTER: u32 = 0x1_0001;
const MOUSE: u32 = 0x1_0002;
/// No report is longer, in bits.
const LONGEST: u64 = 1 << 16;

#[derive(Clone, Copy, Default)]
struct Global {
    page: u32,
    size: u32,
    count: u32,
    id: u8,
}

impl Layout {
    /// What every mouse sends in the boot protocol. It has no wheel.
    pub const BOOT: Self = {
        const fn button(at: u32) -> Field {
            Field { at, size: 1 }
        }
        let (x, y) = (Field { at: 8, size: 8 }, Field { at: 16, size: 8 });
        Self { id: 0, x, y, wheel: Field { at: 0, size: 0 }, buttons: [button(0), button(1), button(2)], bits: 24 }
    };

    /// The first report with relative motion of a mouse
    pub fn parse(mut descriptor: &[u8]) -> Option<Self> {
        let (mut g, mut saved) = (Global::default(), vec![]);
        let (mut usages, mut lowest): (Vec<(u32, u32)>, _) = (vec![], 0);
        let mut application = 0;
        let mut layouts: Vec<Layout> = vec![];
        while let Some((&head, rest)) = descriptor.split_first() {
            let size = if head == 0xFE { *rest.first()? as usize + 2 } else { [0, 1, 2, 4][head as usize & 3] };
            if size > rest.len() {
                break;
            }
            let (data, rest) = rest.split_at(size);
            descriptor = rest;
            if head == 0xFE {
                continue; // a long item; none has a meaning
            }
            let value = data.iter().rev().fold(0, |v, &b| v << 8 | b as u32);
            // Usages of up to 2 bytes belong to the page that is current in the end.
            let whole = |u: u32| if u >> 16 == 0 { g.page << 16 | u } else { u };
            match head & 0xFC {
                0x04 => g.page = value & 0xFFFF,
                0x74 => g.size = value,
                0x84 => g.id = value as u8,
                0x94 => g.count = value,
                0xA4 => saved.push(g),
                0xB4 => g = saved.pop()?,
                0x08 => usages.push((value, value)),
                0x18 => lowest = value,
                0x28 => usages.push((lowest, value)),
                0xA0 if value == 1 => application = whole(usages.first().map_or(0, |u| u.0)),
                0x80 => {
                    let known = layouts.iter().position(|l| l.id == g.id);
                    let i = known.unwrap_or(layouts.len());
                    if known.is_none() {
                        layouts.push(Layout { id: g.id, bits: if g.id != 0 { 8 } else { 0 }, ..Layout::default() });
                    }
                    let l = &mut layouts[i];
                    let bits = l.bits as u64 + g.count as u64 * g.size as u64;
                    if bits > LONGEST {
                        return None;
                    }
                    let (constant, variable, relative) = (value & 1 != 0, value & 2 != 0, value & 4 != 0);
                    let useful = !constant && variable && (1..=32).contains(&g.size) && matches!(application, POINTER | MOUSE);
                    // The fields of interest are never far behind in a long list.
                    for n in 0..if useful { g.count.min(64) } else { 0 } {
                        let Some(usage) = nth(&usages, n) else { break };
                        let field = match whole(usage) {
                            X if relative => &mut l.x,
                            Y if relative => &mut l.y,
                            WHEEL if relative => &mut l.wheel,
                            b @ FIRST_BUTTON..=LAST_BUTTON => &mut l.buttons[(b - FIRST_BUTTON) as usize],
                            _ => continue,
                        };
                        if field.size == 0 {
                            *field = Field { at: l.bits + n * g.size, size: g.size };
                        }
                    }
                    l.bits = bits as u32;
                }
                _ => {}
            }
            if head & 0x0C == 0 {
                (usages, lowest) = (vec![], 0); // they are only for one main item
            }
        }
        layouts.into_iter().find(|l| l.x.size != 0 && l.y.size != 0)
    }

    pub fn has_wheel(&self) -> bool {
        self.wheel.size != 0
    }
    /// How long a report is that begins like this one
    pub fn len(&self, report: &[u8]) -> usize {
        if self.is_ours(report) { self.bits.div_ceil(8) as usize } else { 0 }
    }
    fn is_ours(&self, report: &[u8]) -> bool {
        self.id == 0 || report.first() == Some(&self.id)
    }
    pub fn read(&self, report: &[u8]) -> Option<Motion> {
        let button = |i: usize| ((self.buttons[i].read(report) != 0) as u8) << i;
        self.is_ours(report).then(|| Motion {
            x: self.x.read(report),
            y: self.y.read(report),
            wheel: self.wheel.read(report),
            buttons: button(0) | button(1) | button(2),
        })
    }
}

/// The usage of field `n`. The last one also counts for all further fields.
fn nth(usages: &[(u32, u32)], mut n: u32) -> Option<u32> {
    for &(from, to) in usages {
        let more = to.saturating_sub(from);
        if n <= more {
            return Some(from + n);
        }
        n -= more + 1;
    }
    usages.last().map(|u| u.1)
}
