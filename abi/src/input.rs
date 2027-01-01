//! Keyboard and mouse events

/// What /dev/input delivers.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct InputEvent {
    pub kind: u8,
    /// Key: 1 if pressed, 0 if released. Mouse: bit 0 left, 1 right, 2 middle.
    pub state: u8,
    /// Key: PC/AT set 1 scan code, plus 0x80 for the 0xE0 group. Mouse: motion.
    pub x: i16,
    /// Mouse: motion, down is positive
    pub y: i16,
    /// Mouse: wheel, down is positive
    pub wheel: i16,
}
impl InputEvent {
    pub const SIZE: usize = 8;
    pub const KEY: u8 = 1;
    pub const MOUSE: u8 = 2;
    pub fn to_bytes(self) -> [u8; 8] {
        let ([a, b], [c, d], [e, f]) = (self.x.to_le_bytes(), self.y.to_le_bytes(), self.wheel.to_le_bytes());
        [self.kind, self.state, a, b, c, d, e, f]
    }
    pub fn from_bytes(r: [u8; 8]) -> Self {
        let n = |i: usize| i16::from_le_bytes([r[i], r[i + 1]]);
        Self { kind: r[0], state: r[1], x: n(2), y: n(4), wheel: n(6) }
    }
}
