//! Size, spacing, decoration and behavior of an element.
use crate::{menu::Menu, state::Handler};
use alloc::rc::Rc;
use canvas::{Style, MONO};

pub(crate) type Pointer = Rc<dyn Fn(i32, i32, i32, i32)>;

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
    pub(crate) style: Style,
    pub(crate) one_line: bool,
    pub(crate) strike: bool,
    pub(crate) on_click: Option<Handler>,
    pub(crate) radius: i32,
    pub(crate) elevation: i32,
    pub(crate) offset: (i32, i32),
    pub(crate) on_pointer: Option<Pointer>,
    pub(crate) on_key: Option<Rc<dyn Fn(u16)>>,
    pub(crate) on_double_click: Option<Handler>,
    pub(crate) context_menu: Option<Rc<dyn Fn(&mut Menu)>>,
    pub(crate) autofocus: bool,
    /// Takes all input away from what is behind it
    pub(crate) modal: bool,
    /// Lights up under the pointer, as what can be clicked does
    pub(crate) lights_up: bool,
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
    /// What text looks like, such as `style::HEADING`, also in a field
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }
    /// Text with characters that are all as wide as each other, such as code
    pub fn mono(self) -> Self {
        self.style(MONO)
    }
    /// Cut text that is too long, and end it with "…", instead of breaking it
    /// into lines.
    pub fn one_line(mut self) -> Self {
        self.one_line = true;
        self
    }
    /// Cross text out
    pub fn strike(mut self, on: bool) -> Self {
        self.strike = on;
        self
    }
    /// Round the corners of the background and border.
    pub fn radius(mut self, r: i32) -> Self {
        self.radius = r;
        self
    }
    /// Cast a shadow, as if this high above what is behind.
    pub fn elevation(mut self, height: i32) -> Self {
        self.elevation = height.clamp(0, 12);
        self
    }
    /// Draw away from the place that layout gives, without moving neighbors.
    pub fn offset(mut self, x: i32, y: i32) -> Self {
        self.offset = (x, y);
        self
    }
    /// Called while the mouse button is held on the element, with the position
    /// in it and its size: (x, y, width, height).
    pub fn on_pointer(mut self, f: impl Fn(i32, i32, i32, i32) + 'static) -> Self {
        self.on_pointer = Some(Rc::new(f));
        self
    }
    /// Called with the key code of keys pressed while it has the keyboard.
    pub fn on_key(mut self, f: impl Fn(u16) + 'static) -> Self {
        self.on_key = Some(Rc::new(f));
        self
    }
    /// Make the element react to clicks, and to Enter or Space when it has the
    /// keyboard.
    pub fn on_click(mut self, f: impl Fn() + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
    /// Called at the second of two quick clicks. The first one is a click.
    pub fn on_double_click(mut self, f: impl Fn() + 'static) -> Self {
        self.on_double_click = Some(Rc::new(f));
        self
    }
    /// The menu that the right mouse button opens. `items` runs when it does.
    pub fn context_menu(mut self, items: impl Fn(&mut Menu) + 'static) -> Self {
        self.context_menu = Some(Rc::new(items));
        self
    }
    /// Give it the keyboard when it appears.
    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }
}
