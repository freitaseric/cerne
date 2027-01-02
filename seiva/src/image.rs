//! Pictures made of pixels.
use crate::layout::Kind;
use crate::{Modifier, Ui};
use alloc::{rc::Rc, vec::Vec};
use canvas::{rect, Canvas, Rect};
use core::cell::RefCell;
use core::panic::Location;

/// A picture in memory. Cloning it is cheap.
#[derive(Clone)]
pub struct Image(Rc<Pixels>);

struct Pixels {
    w: i32,
    h: i32,
    pixels: Vec<u32>,
    /// As last drawn: width, height and pixels
    scaled: RefCell<(i32, i32, Vec<u32>)>,
}

impl Image {
    /// Pixels are 0xAARRGGBB, line by line; those with AA = 0xFF are opaque.
    pub fn new(w: i32, h: i32, pixels: Vec<u32>) -> Self {
        assert!(w > 0 && h > 0 && pixels.len() == w as usize * h as usize, "{w}x{h} needs as many pixels");
        Self(Rc::new(Pixels { w, h, pixels, scaled: RefCell::default() }))
    }
    /// Read a PNG file. A program on Cerne has 32 MiB of memory; to use less for
    /// this, call `picture::decode` with limits of your own.
    pub fn from_png(file: &[u8]) -> Result<Self, picture::Error> {
        let p = picture::decode(file, &picture::Limits { side: 8192, memory: 20 << 20 })?;
        Ok(Self::new(p.w, p.h, p.pixels))
    }
    pub fn size(&self) -> (i32, i32) {
        (self.0.w, self.0.h)
    }
    /// The largest size within `room` that has the picture's proportions
    pub(crate) fn fit(&self, room: (i32, i32)) -> (i32, i32) {
        let (w, h) = (self.0.w as i64, self.0.h as i64);
        let (rw, rh) = (room.0.max(0) as i64, room.1.max(0) as i64);
        let (a, b) = if rw * h <= rh * w { (rw, rw * h / w) } else { (rh * w / h, rh) };
        (a as i32, b as i32)
    }
    pub(crate) fn draw(&self, c: &mut Canvas, room: Rect) {
        let (w, h) = self.fit((room.w, room.h));
        if w == 0 || h == 0 {
            return;
        }
        let (pw, ph) = (w * c.scale(), h * c.scale());
        let mut scaled = self.0.scaled.borrow_mut();
        if (scaled.0, scaled.1) != (pw, ph) {
            *scaled = (pw, ph, picture::scale(&self.0.pixels, self.size(), (pw, ph)));
        }
        c.picture(rect(room.x + (room.w - w) / 2, room.y + (room.h - h) / 2, w, h), &scaled.2);
    }
}

impl Ui<'_> {
    /// A picture, as large as it fits into the element, in the middle. Without
    /// a size, the element is as large as the picture, if there is room.
    #[track_caller]
    pub fn image(&mut self, modifier: Modifier, image: &Image) {
        let key = self.place(Location::caller());
        self.add(key, modifier, Kind::Image(image.clone()), Vec::new());
    }
}
