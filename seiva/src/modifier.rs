//! Size, spacing, decoration and behavior of an element.
use crate::state::Handler;
use alloc::rc::Rc;

/// Position across the direction of a column or row
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}
/// Distribution along the direction of a column or row
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Arrange {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
}

/// Unlike in Compose, the order of calls makes no difference: an element has,
/// from the outside in, a border, a background, padding, and its content.
#[derive(Clone, Default)]
pub struct Modifier {
    pub(crate) padding: [i32; 4], // left, top, right, bottom
    pub(crate) width: Option<i32>,
    pub(crate) height: Option<i32>,
    pub(crate) fill_width: bool,
    pub(crate) fill_height: bool,
    pub(crate) weight: i32,
    pub(crate) gap: i32,
    pub(crate) align: Align,
    pub(crate) arrange: Arrange,
    pub(crate) background: Option<u32>,
    pub(crate) border: Option<u32>,
    pub(crate) color: Option<u32>,
    pub(crate) scale: i32,
    pub(crate) strike: bool,
    pub(crate) on_click: Option<Handler>,
}

impl Modifier {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn padding(self, all: i32) -> Self {
        self.padding_xy(all, all)
    }
    pub fn padding_xy(mut self, x: i32, y: i32) -> Self {
        self.padding = [x, y, x, y];
        self
    }
    pub fn width(mut self, w: i32) -> Self {
        self.width = Some(w);
        self
    }
    pub fn height(mut self, h: i32) -> Self {
        self.height = Some(h);
        self
    }
    pub fn size(self, w: i32, h: i32) -> Self {
        self.width(w).height(h)
    }
    pub fn fill_width(mut self) -> Self {
        self.fill_width = true;
        self
    }
    pub fn fill_height(mut self) -> Self {
        self.fill_height = true;
        self
    }
    pub fn fill(self) -> Self {
        self.fill_width().fill_height()
    }
    /// Take a share of the space that is left in the surrounding column or row.
    pub fn weight(mut self, share: i32) -> Self {
        self.weight = share.max(0);
        self
    }
    /// Space between the children
    pub fn gap(mut self, gap: i32) -> Self {
        self.gap = gap;
        self
    }
    pub fn align(mut self, a: Align) -> Self {
        self.align = a;
        self
    }
    pub fn arrange(mut self, a: Arrange) -> Self {
        self.arrange = a;
        self
    }
    /// Colors are 0xRRGGBB.
    pub fn background(mut self, color: u32) -> Self {
        self.background = Some(color);
        self
    }
    pub fn border(mut self, color: u32) -> Self {
        self.border = Some(color);
        self
    }
    /// Of text
    pub fn color(mut self, color: u32) -> Self {
        self.color = Some(color);
        self
    }
    /// Text in a multiple of the normal size
    pub fn scale(mut self, n: i32) -> Self {
        self.scale = n;
        self
    }
    /// Cross text out
    pub fn strike(mut self, on: bool) -> Self {
        self.strike = on;
        self
    }
    /// Make the element react to clicks, and to Enter or Space when it has the
    /// keyboard.
    pub fn on_click(mut self, f: impl Fn() + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}
