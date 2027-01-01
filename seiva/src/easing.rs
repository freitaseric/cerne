//! Curves for animations. Time and result go from 0 to 1000; a curve may go
//! past the ends on the way, and any function of this shape is one.

pub type Easing = fn(i32) -> i32;

pub const LINEAR: Easing = |t| t;
pub const EASE_IN: Easing = |t| (t as i64 * t as i64 * t as i64 / 1_000_000) as i32;
pub const EASE_OUT: Easing = |t| 1000 - EASE_IN(1000 - t);
pub const EASE_IN_OUT: Easing = |t| if t < 500 { EASE_IN(2 * t) / 2 } else { 1000 - EASE_IN(2000 - 2 * t) / 2 };
/// Goes a little too far and comes back
pub const OVERSHOOT: Easing = |t| {
    let u = (t - 1000) as i64;
    (1000 + (2700 * u * u * u / 1_000_000 + 1700 * u * u / 1000) / 1000) as i32
};
