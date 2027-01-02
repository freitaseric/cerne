//! Shapes with smooth edges: how much of each pixel is inside of an outline.
//! Without floating point, which programs on Cerne cannot use quickly.
use crate::{rect, Rect};
pub(crate) use font::Step;

pub(crate) type Point = (i32, i32);
/// Parts of a pixel that positions of outlines are in
pub(crate) const ONE: i32 = 256;
/// Pixels of a strip that is worked on at once. It is on the stack.
const STRIP: usize = 2048;

/// Draw the inside of an outline: calls `paint(x, y, cover)` with 1 to 256 for
/// the pixels of `area` that it touches. Parts that overlap must run the same
/// way around; holes the other way. `outline` is called for every strip.
pub(crate) fn fill(area: Rect, outline: impl Fn(&mut dyn FnMut(Step)), mut paint: impl FnMut(i32, i32, u32)) {
    if area.is_empty() {
        return;
    }
    assert!(area.w < STRIP as i32);
    // One more, for what an edge in the last pixel passes on to the right
    let width = area.w as usize + 1;
    let rows = (STRIP / width) as i32;
    for top in (area.y..area.y + area.h).step_by(rows as usize) {
        let mut cells = [0; STRIP];
        let strip = rect(area.x, top, area.w, rows.min(area.y + area.h - top));
        let (mut at, mut start) = ((0, 0), (0, 0));
        outline(&mut |step| {
            let to = match step {
                Step::Move(p) => p,
                Step::Line(p) => p,
                Step::Curve(a, b, p) => {
                    let mut from = at;
                    flatten(at, a, b, p, |p| edge(&mut cells, strip, core::mem::replace(&mut from, p), p));
                    at = p;
                    return;
                }
            };
            if let Step::Move(_) = step {
                // Close the last shape, if it was not.
                edge(&mut cells, strip, at, start);
                start = to;
            } else {
                edge(&mut cells, strip, at, to);
            }
            at = to;
        });
        edge(&mut cells, strip, at, start);
        for (y, row) in (top..top + strip.h).zip(cells.chunks(width)) {
            let mut sum = 0;
            for (x, cell) in (area.x..area.x + area.w).zip(row) {
                sum += cell;
                let cover = (sum.unsigned_abs() + 128 >> 8).min(256);
                if cover > 0 {
                    paint(x, y, cover);
                }
            }
        }
    }
}

/// Split a curve into lines that are at most 1/16 of a pixel away from it.
pub(crate) fn flatten(a: Point, b: Point, c: Point, d: Point, mut line: impl FnMut(Point)) {
    let bend = |f: fn(&Point) -> i32| {
        let [a, b, c, d] = [&a, &b, &c, &d].map(f);
        (a - 2 * b + c).abs().max((b - 2 * c + d).abs())
    };
    let n = (1 + (bend(|p| p.0).max(bend(|p| p.1)) as u32 / 16).isqrt()) as i64;
    for i in 1..n {
        let (t, s) = (i, n - i);
        let [wa, wb, wc, wd] = [s * s * s, 3 * s * s * t, 3 * s * t * t, t * t * t];
        let at = |f: fn(&Point) -> i32| {
            let [a, b, c, d] = [&a, &b, &c, &d].map(|p| f(p) as i64);
            ((a * wa + b * wb + c * wc + d * wd) / (n * n * n)) as i32
        };
        line((at(|p| p.0), at(|p| p.1)));
    }
    line(d);
}

/// Add what an edge changes: in each row, the sum of the cells up to a pixel is
/// how much of it is to the right of the edges, in 65536ths.
fn edge(cells: &mut [i32], area: Rect, from: Point, to: Point) {
    let (top, bottom, down) = if from.1 <= to.1 { (from, to, 1) } else { (to, from, -1) };
    let width = area.w as usize + 1;
    let (first, last) = (top.1.max(area.y * ONE), bottom.1.min((area.y + area.h) * ONE));
    let x_at = |y: i32| {
        let part = (bottom.0 - top.0) as i64 * (y - top.1) as i64 / (bottom.1 - top.1) as i64;
        top.0 + part as i32 - area.x * ONE
    };
    let mut y = first;
    while y < last {
        let line = y.div_euclid(ONE);
        let end = ((line + 1) * ONE).min(last);
        let row = &mut cells[(line - area.y) as usize * width..][..width];
        let (a, b) = (x_at(y), x_at(end));
        let (left, right, high) = (a.min(b), a.max(b), (end - y) * down);
        y = end;
        if right <= 0 {
            row[0] += high * ONE;
            continue;
        }
        // The part of the edge in each column, but not beyond the area
        let (mut x, mut done) = (left, 0);
        while x < area.w * ONE {
            let column = x.max(0) / ONE;
            let next = if x < 0 { 0 } else { (column + 1) * ONE }.min(right);
            let upto = if next == right { high } else { high * (next - left) / (right - left) };
            let (part, middle) = (upto - done, ((x + next) / 2 - column * ONE).max(0));
            row[column as usize] += part * (ONE - middle);
            row[column as usize + 1] += part * middle;
            (x, done) = (next, upto);
            if next == right {
                break;
            }
        }
    }
}

/// Corners of a line with its curves made straight. More would not be seen at
/// the sizes of icons; they are left out.
const CORNERS: usize = 160;

/// The outlines of lines of this width along all parts of `path`. Those that
/// end where they begin are closed.
pub(crate) fn strokes(path: impl Fn(&mut dyn FnMut(Step)), width: i32, out: &mut dyn FnMut(Step)) {
    let (mut points, mut n) = ([(0, 0); CORNERS], 0);
    let mut end = |points: &[Point]| match points {
        [a, .., z] if a == z => stroke(&points[1..], width, true, out),
        [_, _, ..] => stroke(points, width, false, out),
        _ => {}
    };
    path(&mut |step| {
        let from = points[n.max(1) - 1];
        let mut add = |p: Point| {
            if n == 0 || points[n - 1] != p {
                n = (n + 1).min(CORNERS);
                points[n - 1] = p;
            }
        };
        match step {
            Step::Move(p) => {
                end(&points[..n]);
                (points[0], n) = (p, 1);
            }
            Step::Line(p) => add(p),
            Step::Curve(a, b, p) => flatten(from, a, b, p, add),
        }
    });
    end(&points[..n]);
}
/// The outline of a line of this width along `points`, with round ends and
/// corners. `closed` joins its ends.
pub(crate) fn stroke(points: &[Point], width: i32, closed: bool, out: &mut dyn FnMut(Step)) {
    let n = points.len();
    let at = |i: usize| points[i % n];
    // A quarter turn from the direction of a part, half the width long
    let side = |a: Point, b: Point| toward((a.1 - b.1, b.0 - a.0), width / 2);
    let parts = if closed { n } else { n - 1 };
    for back in [false, true] {
        let mut first = !back || closed;
        for i in 0..parts {
            let i = if back { parts - 1 - i } else { i };
            let (a, b, c) = if back {
                (at(i + 1), at(i), (closed || i > 0).then(|| at(i + n - 1)))
            } else {
                (at(i), at(i + 1), (closed || i + 1 < parts).then(|| at(i + 2)))
            };
            let s = side(a, b);
            let p = (a.0 + s.0, a.1 + s.1);
            out(if first { Step::Move(p) } else { Step::Line(p) });
            first = false;
            out(Step::Line((b.0 + s.0, b.1 + s.1)));
            let next = c.map_or((-s.0, -s.1), |c| side(b, c));
            let turn = s.0 as i64 * next.1 as i64 - s.1 as i64 * next.0 as i64;
            if c.is_none() || turn < 0 {
                round(b, s, next, width / 2, 4, out);
            } else {
                // The inner side of a corner. Going through its middle keeps
                // the way around.
                out(Step::Line(b));
            }
        }
    }
}
/// `v` with another length
fn toward(v: Point, length: i32) -> Point {
    let now = ((v.0 as i64 * v.0 as i64 + v.1 as i64 * v.1 as i64) as u64).isqrt().max(1) as i64;
    ((v.0 as i64 * length as i64 / now) as i32, (v.1 as i64 * length as i64 / now) as i32)
}
/// Lines along a circle from `a` to `b`, both seen from its center
fn round(center: Point, a: Point, b: Point, radius: i32, depth: u32, out: &mut dyn FnMut(Step)) {
    let between = (a.0 + b.0, a.1 + b.1);
    // Half a turn has no direction between its ends: it goes around the end.
    let middle = if between.0.abs() + between.1.abs() < 4 { (a.1, -a.0) } else { between };
    let middle = toward(middle, radius);
    if depth > 0 && (a.0 - b.0).abs() + (a.1 - b.1).abs() > ONE / 2 {
        round(center, a, middle, radius, depth - 1, out);
        round(center, middle, b, radius, depth - 1, out);
    } else {
        out(Step::Line((center.0 + b.0, center.1 + b.1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: i32 = 24;

    fn drawn(area: Rect, outline: impl Fn(&mut dyn FnMut(Step))) -> [[u32; W as usize]; W as usize] {
        let mut out = [[0; W as usize]; W as usize];
        fill(area, outline, |x, y, cover| {
            assert!(area.contains(x, y));
            out[y as usize][x as usize] = cover;
        });
        out
    }

    /// Against counting 16 x 16 points of each pixel
    #[test]
    fn polygons_cover_what_is_inside_them() {
        let mut seed = 1u32;
        let mut random = |n: i32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as i32 % n
        };
        for round in 0..300 {
            // Triangles, also larger than the area
            let p: [Point; 3] = core::array::from_fn(|_| (random(40 * ONE) - 8 * ONE, random(40 * ONE) - 8 * ONE));
            let area = if round % 2 == 0 { rect(0, 0, W, W) } else { rect(3, 5, 11, 7) };
            let out = drawn(area, |f| {
                f(Step::Move(p[0]));
                f(Step::Line(p[1]));
                f(Step::Line(p[2]));
            });
            for (x, y) in (0..W * W).map(|i| (i % W, i / W)).filter(|&(x, y)| area.contains(x, y)) {
                let inside = (0..256).filter(|i| {
                    let (px, py) = (x * ONE + i % 16 * 16 + 8, y * ONE + i / 16 * 16 + 8);
                    let sides = [0, 1, 2].map(|i| {
                        let (a, b) = (p[i], p[(i + 1) % 3]);
                        (b.0 - a.0) as i64 * (py - a.1) as i64 - (b.1 - a.1) as i64 * (px - a.0) as i64
                    });
                    sides.iter().all(|&s| s >= 0) || sides.iter().all(|&s| s <= 0)
                });
                let (is, should) = (out[y as usize][x as usize] as i32, inside.count() as i32);
                assert!((is - should).abs() < 24, "{p:?} at {x} {y}: {is}, not {should}");
            }
        }
    }

    #[test]
    fn strokes_are_as_wide_as_they_should_be() {
        let line = [(4 * ONE, 8 * ONE), (16 * ONE, 8 * ONE), (16 * ONE, 18 * ONE)];
        for closed in [false, true] {
            let out = drawn(rect(0, 0, W, W), |f| stroke(&line, 2 * ONE, closed, f));
            let at = |x: usize, y: usize| out[y][x];
            // Along the first part, around the corner, and nothing beside it
            assert_eq!([at(10, 6), at(10, 7), at(10, 8), at(10, 9)], [0, 256, 256, 0], "{closed}");
            assert_eq!([at(14, 14), at(15, 14), at(16, 14), at(17, 14)], [0, 256, 256, 0], "{closed}");
            assert!((120..230).contains(&at(16, 7)), "a round corner: {}", at(16, 7));
            assert_eq!(at(18, 20), 0);
        }
        // A dot is round.
        let out = drawn(rect(0, 0, W, W), |f| stroke(&[(8 * ONE, 8 * ONE), (8 * ONE + 1, 8 * ONE)], 8 * ONE, false, f));
        let all: u32 = out.iter().flatten().sum();
        assert!(all.abs_diff(256 * 50) < 256, "{all}"); // 16 pi
    }
}
