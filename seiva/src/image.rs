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
            *scaled = (pw, ph, self.scale_to(pw, ph));
        }
        c.picture(rect(room.x + (room.w - w) / 2, room.y + (room.h - h) / 2, w, h), &scaled.2);
    }
    /// Every pixel is the average of those that it stands for.
    fn scale_to(&self, w: i32, h: i32) -> Vec<u32> {
        let (from, w, h) = (&self.0, w as usize, h as usize);
        let (fw, fh) = (from.w as usize, from.h as usize);
        let part = |i: usize, n: usize, of: usize| (i * of / n, ((i + 1) * of / n).max(i * of / n + 1));
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            let (top, bottom) = part(y, h, fh);
            for x in 0..w {
                let (left, right) = part(x, w, fw);
                let (mut sum, mut alpha) = ([0u64; 3], 0);
                for line in top..bottom {
                    for p in &from.pixels[line * fw + left..line * fw + right] {
                        let a = (p >> 24) as u64;
                        alpha += a;
                        for (s, shift) in sum.iter_mut().zip([16, 8, 0]) {
                            *s += (p >> shift & 0xFF) as u64 * a;
                        }
                    }
                }
                let n = ((bottom - top) * (right - left)) as u64;
                let [r, g, b] = sum.map(|s| (s / alpha.max(1)) as u32);
                out.push(((alpha / n) as u32) << 24 | r << 16 | g << 8 | b);
            }
        }
        out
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
