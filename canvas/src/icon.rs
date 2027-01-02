//! Icons of the system's programs, and symbols in one color. Both are drawn
//! from shapes on a field of 256 x 256, at any size.
use crate::{blend, raster, raster::ONE, rect, Canvas, Rect};
use raster::{Point, Step};

/// Commands, each a letter and numbers: `Mx y` begins a shape, `Lx y` and `Cx y
/// x y x y` go on with a line and a curve, `Z` goes back to the beginning.
/// Whole shapes: `Ox y radius` is a circle, `Rx y w h radius` a rectangle with
/// round corners. Shapes filled together must all run clockwise.
type Path = &'static str;

struct Shape {
    /// Of the line along the path; 0 fills it.
    width: i32,
    /// At the top and at the bottom of the icon, 0xAARRGGBB
    colors: (u32, u32),
    path: Path,
}
const fn area(top: u32, bottom: u32, path: Path) -> Shape {
    Shape { width: 0, colors: (top, bottom), path }
}
const fn solid(color: u32, path: Path) -> Shape {
    area(color, color, path)
}
const fn line(width: i32, color: u32, path: Path) -> Shape {
    Shape { width, colors: (color, color), path }
}

/// Almost a rounded rectangle, but the bend of its corners begins slowly.
const TILE: Path = "M84 0 L172 0 C232 0 256 24 256 84 L256 172 C256 232 232 256 172 256 L84 256 C24 256 0 232 0 172 L0 84 C0 24 24 0 84 0";
/// The same, just inside of it
const EDGE: Path = "M84 2 L172 2 C231 2 254 25 254 84 L254 172 C254 231 231 254 172 254 L84 254 C25 254 2 231 2 172 L2 84 C2 25 25 2 84 2";
const WHITE: u32 = 0xFFFF_FFFF;
const GEAR: [Path; 2] = [
    "O128 128 45",
    "M128 66 L128 46 M172 84 L186 70 M190 128 L210 128 M172 172 L186 186 M128 190 L128 210 M84 172 L70 186 M66 128 L46 128 M84 84 L70 70",
];
const CAN: [Path; 2] = ["M64 82 L192 82 M108 80 L108 62 L148 62 L148 80", "M77 86 L85 194 L171 194 L179 86 M113 112 L115 166 M143 112 L141 166"];

/// The tile, and what is on it
fn icon(name: &str) -> &'static [Shape] {
    const fn tile(top: u32, bottom: u32) -> Shape {
        area(0xFF00_0000 | top, 0xFF00_0000 | bottom, TILE)
    }
    match name {
        "terminal" => const { &[
            tile(0x4A505A, 0x15181C),
            line(20, 0xFF7F_E3C0, "M66 84 L112 128 L66 172"),
            line(20, WHITE, "M134 174 L190 174"),
        ] },
        "files" => const { &[
            tile(0x6CC4FF, 0x1B74E4),
            solid(0xFFD3_EBFF, "M48 78 C48 68 54 62 64 62 L98 62 C104 62 108 64 112 68 L124 80 L192 80 C202 80 208 86 208 96 L208 130 L48 130"),
            area(WHITE, 0xFFE4_F1FF, "R48 94 160 102 16"),
        ] },
        "editor" => const { &[
            tile(0xFFFFFF, 0xDDE2EA),
            line(12, 0xFFAE_B7C4, "M58 74 L170 74 M58 108 L146 108 M58 142 L112 142 M58 176 L92 176"),
            solid(0xFFF5_9A23, "M184 90 L212 118 L146 184 L118 156"),
            solid(0xFFFB_C26B, "M184 90 L198 104 L132 170 L118 156"),
            solid(0xFFEF_6F7B, "M196 78 C202 72 210 72 216 78 L224 86 C230 92 230 100 224 106 L212 118 L184 90"),
            solid(0xFF3A_404A, "M118 156 L146 184 L106 196"),
        ] },
        "settings" => const { &[
            tile(0xB4BAC4, 0x5B626E),
            line(36, WHITE, GEAR[0]),
            line(30, WHITE, GEAR[1]),
        ] },
        "monitor" => const { &[
            tile(0x2C4250, 0x0D151B),
            line(4, 0x40FF_FFFF, "M40 88 L216 88 M40 128 L216 128 M40 168 L216 168"),
            line(15, 0xFF55_E08F, "M40 134 L82 134 L104 76 L138 186 L162 110 L174 134 L216 134"),
        ] },
        "calculator" => const { &[
            tile(0x656B76, 0x24272D),
            solid(0xFFCF_E8DC, "R52 46 152 48 12"),
            solid(0xFFEC_EEF2, "O70 128 17 O109 128 17 O148 128 17 O70 166 17 O109 166 17 O148 166 17 O70 204 17 O109 204 17 O148 204 17"),
            solid(0xFFFF_9F2E, "O187 128 17 O187 166 17 O187 204 17"),
        ] },
        "clock" => const { &[
            tile(0x3C4049, 0x111317),
            area(WHITE, 0xFFE6_E9EE, "O128 128 88"),
            line(8, 0xFF9A_A1AC, "M128 54 L128 62 M128 194 L128 202 M54 128 L62 128 M194 128 L202 128"),
            line(13, 0xFF23_272E, "M128 128 L128 76 M128 128 L164 150"),
            line(6, 0xFFF0_6A2A, "M116 148 L160 74"),
            solid(0xFFF0_6A2A, "O128 128 10"),
        ] },
        "installer" => const { &[
            tile(0x8E8BFF, 0x4A3FD0),
            line(20, WHITE, "M128 52 L128 140 M90 106 L128 144 L166 106"),
            line(20, 0xFFD8_D6FF, "M62 148 L62 188 C62 196 66 200 74 200 L182 200 C190 200 194 196 194 188 L194 148"),
        ] },
        "store" => const { &[
            tile(0x4FD6C0, 0x12806F),
            line(15, 0xFFD2_F7EF, "M96 104 L96 84 C96 40 160 40 160 84 L160 104"),
            area(WHITE, 0xFFE2_F7F2, "M72 92 L184 92 C190 92 194 96 195 102 L204 190 C205 200 200 206 190 206 L66 206 C56 206 51 200 52 190 L61 102 C62 96 66 92 72 92"),
            line(13, 0xFF1C_9683, "M100 126 C100 166 156 166 156 126"),
        ] },
        "music" => const { &[
            tile(0xFF7A8F, 0xE0265E),
            line(15, WHITE, "M104 176 L104 76 L184 60 L184 160"),
            solid(WHITE, "M97 70 L191 51 L191 90 L97 109 O84 178 27 O164 162 27"),
        ] },
        "photos" => const { &[
            tile(0x8FD3FF, 0xFFE3B0),
            solid(0xFFFF_C83D, "O182 80 26"),
            solid(0xFF5D_A884, "M0 184 C40 130 62 112 84 112 C112 112 134 164 196 236 L172 256 L84 256 C24 256 0 232 0 172"),
            solid(0xFF2F_7D63, "M76 256 C120 196 146 160 176 160 C200 160 226 182 256 212 C250 244 224 256 172 256"),
        ] },
        "network" => const { &[
            tile(0x5FB2FF, 0x2456D6),
            line(13, 0xFFCF_E4FF, "M128 84 L128 128 M74 172 L74 142 C74 132 78 128 88 128 L168 128 C178 128 182 132 182 142 L182 172"),
            solid(WHITE, "R98 44 60 46 12 R46 164 56 46 12 R154 164 56 46 12"),
        ] },
        "trash" => const { &[
            tile(0xFAFBFC, 0xC9CFD8),
            line(13, 0xFF5B_6370, CAN[0]),
            line(13, 0xFF5B_6370, CAN[1]),
        ] },
        "applications" => const { &[
            tile(0xA9B0BB, 0x666D79),
            solid(WHITE, "R52 52 40 40 11 R108 52 40 40 11 R164 52 40 40 11 R52 108 40 40 11 R108 108 40 40 11 R164 108 40 40 11 R52 164 40 40 11 R108 164 40 40 11 R164 164 40 40 11"),
        ] },
        _ => const { &[
            tile(0x93A4BD, 0x4E5F7A),
            area(WHITE, 0xFFE3_E9F2, "R48 62 160 132 18"),
            solid(0xFFB9_C6DA, "M48 80 C48 68 54 62 66 62 L190 62 C202 62 208 68 208 80 L208 94 L48 94"),
            solid(0xFF5F_7090, "O66 78 6 O84 78 6 O102 78 6"),
        ] },
    }
}

/// Simple pictures for buttons and lists, in the color of the text next to them
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Symbol {
    Close,
    Minus,
    Plus,
    Check,
    Left,
    Right,
    Up,
    Down,
    Search,
    Folder,
    Document,
    Gear,
    Power,
    Network,
    Sound,
    Trash,
}

impl Symbol {
    pub const ALL: [Symbol; 16] = {
        use Symbol::*;
        [Close, Minus, Plus, Check, Left, Right, Up, Down, Search, Folder, Document, Gear, Power, Network, Sound, Trash]
    };
    /// Lines with their width, or 0 for what is filled
    fn shapes(self) -> &'static [(i32, Path)] {
        match self {
            Symbol::Close => &[(22, "M64 64 L192 192 M192 64 L64 192")],
            Symbol::Minus => &[(22, "M48 128 L208 128")],
            Symbol::Plus => &[(22, "M48 128 L208 128 M128 48 L128 208")],
            Symbol::Check => &[(24, "M52 136 L104 188 L206 72")],
            Symbol::Left => &[(24, "M156 56 L84 128 L156 200")],
            Symbol::Right => &[(24, "M100 56 L172 128 L100 200")],
            Symbol::Up => &[(24, "M56 156 L128 84 L200 156")],
            Symbol::Down => &[(24, "M56 100 L128 172 L200 100")],
            Symbol::Search => &[(22, "O112 112 66"), (26, "M162 162 L214 214")],
            Symbol::Folder => &[(20, "M30 74 C30 58 38 50 54 50 L94 50 C102 50 106 52 112 58 L128 74 L202 74 C218 74 226 82 226 98 L226 184 C226 200 218 208 202 208 L54 208 C38 208 30 200 30 184 Z M30 108 L226 108")],
            Symbol::Document => &[(20, "M72 28 L146 28 L204 86 L204 208 C204 220 198 228 184 228 L72 228 C58 228 52 220 52 208 L52 48 C52 36 58 28 72 28 Z M142 32 L142 90 L200 90")],
            Symbol::Gear => &[(26, "O128 128 58"), (30, "M128 60 L128 28 M176 80 L199 57 M196 128 L228 128 M176 176 L199 199 M128 196 L128 228 M80 176 L57 199 M60 128 L28 128 M80 80 L57 57")],
            Symbol::Power => &[(22, "M128 32 L128 120 M82 62 C22 100 30 214 128 216 C226 214 234 100 174 62")],
            Symbol::Network => &[(20, "M128 92 L128 128 M60 170 L60 128 L196 128 L196 170"), (20, "R98 34 60 54 8 R30 170 60 54 8 R166 170 60 54 8")],
            Symbol::Sound => &[(0, "M28 100 L72 100 L126 52 L126 204 L72 156 L28 156"), (18, "M28 100 L72 100 L126 52 L126 204 L72 156 L28 156 Z"), (20, "M162 92 C182 112 182 144 162 164 M192 60 C230 98 230 158 192 196")],
            Symbol::Trash => &[(20, "M36 66 L220 66 M96 62 L96 34 L160 34 L160 62"), (20, "M56 72 L68 224 L188 224 L200 72 M106 106 L109 186 M150 106 L147 186")],
        }
    }
}

impl Canvas<'_> {
    /// The icon of a program of the system, by the name of its file in /bin,
    /// such as "terminal"; also "applications" and "trash". Others get one that
    /// stands for any program. `at` should be a square.
    pub fn icon(&mut self, at: Rect, name: &str) {
        for shape in icon(name) {
            self.shape(at, shape);
        }
        // Light ones need an edge on a light background.
        self.shape(at, &line(3, 0x2000_0000, EDGE));
    }
    /// A symbol that fills most of `at`, which should be a square
    pub fn symbol(&mut self, at: Rect, symbol: Symbol, color: u32) {
        let color = 0xFF00_0000 | color;
        for &(width, path) in symbol.shapes() {
            self.shape(at, &Shape { width, colors: (color, color), path });
        }
    }

    fn shape(&mut self, at: Rect, shape: &Shape) {
        let seen = self.physical(at.intersect(self.clip));
        let at = self.physical(at);
        // 256ths of a field that is `w` pixels wide are `w` 256ths of a pixel.
        let place = |p: Point| (at.x * ONE + p.0 * at.w, at.y * ONE + p.1 * at.h);
        let outline = |out: &mut dyn FnMut(Step)| steps(shape.path, &mut |step| {
            out(match step {
                Step::Move(p) => Step::Move(place(p)),
                Step::Line(p) => Step::Line(place(p)),
                Step::Curve(a, b, p) => Step::Curve(place(a), place(b), place(p)),
            })
        });
        let width = shape.width * at.w;
        let (top, bottom) = shape.colors;
        raster::fill(seen, |out| if width > 0 { raster::strokes(&outline, width, out) } else { outline(out) }, |x, y, cover| {
            let color = blend(top, bottom, ((y - at.y) * 256 / at.h) as u32);
            let alpha = top >> 24;
            let p = &mut self.pixels[(y * self.w + x) as usize];
            *p = blend(*p, color, cover * (alpha + (alpha >> 7)) >> 8);
        });
    }
}

fn steps(path: Path, out: &mut dyn FnMut(Step)) {
    let (mut words, mut start) = (path.split_ascii_whitespace(), (0, 0));
    while let Some(word) = words.next() {
        let (command, first) = word.split_at(1);
        let mut first = Some(first);
        let mut number = || first.take().or_else(|| words.next()).and_then(|n| n.parse().ok()).expect("a number");
        match command {
            "M" => {
                start = (number(), number());
                out(Step::Move(start));
            }
            "L" => out(Step::Line((number(), number()))),
            "C" => out(Step::Curve((number(), number()), (number(), number()), (number(), number()))),
            "Z" => out(Step::Line(start)),
            "O" => {
                let (x, y, radius) = (number(), number(), number());
                rounded(rect(x, y, 0, 0).grow(radius), radius, out);
            }
            _ => {
                let r = rect(number(), number(), number(), number());
                rounded(r, number(), out);
            }
        }
    }
}
fn rounded(r: Rect, radius: i32, out: &mut dyn FnMut(Step)) {
    // This makes a curve close to a quarter of a circle.
    let k = radius - (radius * 565 + 512) / 1024;
    let (x, y) = (r.x + r.w, r.y + r.h);
    out(Step::Move((r.x + radius, r.y)));
    out(Step::Line((x - radius, r.y)));
    out(Step::Curve((x - k, r.y), (x, r.y + k), (x, r.y + radius)));
    out(Step::Line((x, y - radius)));
    out(Step::Curve((x, y - k), (x - k, y), (x - radius, y)));
    out(Step::Line((r.x + radius, y)));
    out(Step::Curve((r.x + k, y), (r.x, y - k), (r.x, y - radius)));
    out(Step::Line((r.x, r.y + radius)));
    out(Step::Curve((r.x, r.y + k), (r.x + k, r.y), (r.x + radius, r.y)));
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{vec, vec::Vec};

    const ICONS: [&str; 15] = ["terminal", "files", "editor", "settings", "monitor", "calculator", "clock", "installer", "store",
        "music", "photos", "network", "trash", "applications", "something else"];

    fn drawn(size: i32, clip: Rect, draw: impl FnOnce(&mut Canvas)) -> Vec<u32> {
        let mut pixels = vec![0x123456; (size * size) as usize];
        draw(&mut Canvas::new(&mut pixels, size, size).clipped(clip));
        pixels
    }

    #[test]
    fn icons_and_symbols_stay_in_their_place_at_all_sizes() {
        for size in [1, 16, 24, 40, 77, 128, 256] {
            let (all, at) = (size + 8, rect(4, 4, size, size));
            let mut seen = Vec::new();
            let mut check = |draw: &dyn Fn(&mut Canvas)| {
                let whole = drawn(all, rect(0, 0, all, all), draw);
                for (i, &p) in whole.iter().enumerate() {
                    let i = i as i32;
                    assert!(p == 0x123456 || at.contains(i % all, i / all), "{size}");
                }
                // In parts, as when something in front of it moves
                let half = rect(0, 0, all, all / 2);
                let part = drawn(all, half, draw);
                assert!(part[..(all * (all / 2)) as usize] == whole[..(all * (all / 2)) as usize], "{size}");
                assert!(size < 16 || !seen.contains(&whole), "two look the same");
                seen.push(whole);
            };
            ICONS.iter().for_each(|name| check(&|c| c.icon(at, name)));
            Symbol::ALL.iter().for_each(|&s| check(&|c| c.symbol(at, s, 0xFFFFFF)));
        }
    }
}
