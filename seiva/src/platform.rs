//! Where an application runs.
use crate::{runtime, storage, Content, Edit};
use abi::gui::Event;
use canvas::Canvas;

/// What the program was started with, such as the file to open
pub fn argument() -> alloc::string::String {
    #[cfg(target_os = "none")]
    return crate::state::store(|s| s.argument.borrow().clone());
    #[cfg(not(target_os = "none"))]
    return std::env::args().skip(1).collect::<Vec<_>>().join(" ");
}
#[cfg(target_os = "none")]
pub fn set_argument(raw: &[u8]) {
    let text = core::str::from_utf8(raw).unwrap_or("").trim();
    crate::state::store(|s| *s.argument.borrow_mut() = text.into());
}
/// Close the window once the current handler has finished.
pub fn quit() {
    crate::state::store(|s| s.quit.set(true));
}

/// Do this to the text that has the keyboard, or gets it back when a menu
/// closes: for items such as "Copy" in menus.
pub fn edit(command: Edit) {
    crate::state::store(|s| {
        s.edits.borrow_mut().push(command);
        s.changed.set(true);
    });
}

/// What an application gives to the system, and gets from it
pub(crate) trait System {
    /// Put text into the clipboard. False if it is not there.
    fn copy(&mut self, _text: &str) -> bool {
        false
    }
    fn paste(&mut self) -> alloc::string::String {
        alloc::string::String::new()
    }
    /// In the form of `gui::MENU`
    fn set_menus(&mut self, _menus: &str) {}
    fn set_title(&mut self, _title: &str) {}
    /// One of `gui::shape`
    fn set_pointer(&mut self, _shape: u64) {}
}

pub(crate) trait Platform: System {
    fn size(&self) -> (i32, i32);
    /// The answer to `Event::Resize`; `size` tells whether it worked.
    fn resize(&mut self, _w: i32, _h: i32) {}
    fn canvas(&mut self) -> Canvas<'_>;
    fn present(&mut self);
    /// The next event, or None after `wait_ms`. Without a limit, it may still
    /// return None now and then.
    fn event(&mut self, wait_ms: Option<u64>) -> Option<Event>;
    fn now_ms(&self) -> u64;
    // For hot reload
    fn restored(&mut self) -> alloc::vec::Vec<u8> {
        alloc::vec::Vec::new()
    }
    fn keeps_state(&self) -> bool {
        false
    }
    fn keep(&mut self, _state: alloc::vec::Vec<u8>) {}
}

#[cfg(target_os = "none")]
mod cerne {
    use super::*;
    use abi::gui::{min_size, HOVER, RESIZABLE};
    use alloc::string::String;
    use user::{ui::Window, Errno};

    pub struct Cerne {
        window: Window,
        /// Copied text that is too long for the system's clipboard, which is
        /// empty then. It can be pasted in this window only.
        large: String,
    }
    impl Cerne {
        pub fn open(title: &str, (w, h): (i32, i32), min: Option<(i32, i32)>) -> user::Result<Self> {
            let options = HOVER | min.map_or(0, |(w, h)| RESIZABLE | min_size(w as u16, h as u16));
            // A desktop that does not know all of this refuses it.
            let window = Window::open_with(title, w, h, options).or_else(|e| match e {
                Errno::Invalid => Window::open_with(title, w, h, HOVER),
                e => Err(e),
            });
            Ok(Self { window: window.or_else(|_| Window::open(title, w, h))?, large: String::new() })
        }
    }

    impl System for Cerne {
        fn copy(&mut self, text: &str) -> bool {
            self.large.clear();
            match self.window.copy(text) {
                Err(Errno::TooBig) => {
                    self.large = text.into();
                    self.window.copy("").is_ok()
                }
                result => result.is_ok(),
            }
        }
        fn paste(&mut self) -> String {
            match self.window.paste() {
                Ok(text) if text.is_empty() => self.large.clone(),
                text => text.unwrap_or_default(),
            }
        }
        // The desktop may not have menus, or other shapes of the pointer.
        fn set_menus(&mut self, menus: &str) {
            let _ = self.window.set_menus(menus);
        }
        fn set_title(&mut self, title: &str) {
            self.window.set_title(title);
        }
        fn set_pointer(&mut self, shape: u64) {
            let _ = self.window.set_pointer(shape);
        }
    }
    impl Platform for Cerne {
        fn size(&self) -> (i32, i32) {
            (self.window.w, self.window.h)
        }
        fn resize(&mut self, w: i32, h: i32) {
            // Without memory for it, the window stays as it is.
            let _ = self.window.resize(w, h);
        }
        fn canvas(&mut self) -> Canvas<'_> {
            self.window.canvas()
        }
        fn present(&mut self) {
            self.window.present();
        }
        fn event(&mut self, wait_ms: Option<u64>) -> Option<Event> {
            self.window.event(wait_ms.unwrap_or(user::FOREVER))
        }
        fn now_ms(&self) -> u64 {
            user::uptime_ms()
        }
    }
}

#[cfg(target_os = "none")]
#[doc(hidden)]
pub fn launch(id: &'static str, title: &str, size: (i32, i32), min: &[(i32, i32)], content: Content) {
    storage::set_app(id);
    match cerne::Cerne::open(title, size, min.first().copied()) {
        Ok(mut window) => runtime::run(&mut window, content),
        Err(e) => user::println!("{title}: cannot open a window: {e:?}"),
    }
}

#[cfg(not(target_os = "none"))]
mod dev;

#[cfg(not(target_os = "none"))]
mod pc {
    use super::*;
    use abi::gui::{ALT, CTRL, SHIFT};
    use canvas::key;
    use abi::gui::shape;
    use minifb::{CursorStyle, InputCallback, Key, MouseButton, MouseMode, Window, WindowOptions};
    use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::{Duration, Instant}};

    /// Pixels drawn to each unit of the interface. Screens of Macs are mostly
    /// dense ones, which minifb does not report.
    pub fn density() -> i32 {
        let asked = std::env::var("SEIVA_SCALE").ok().and_then(|s| s.parse::<i32>().ok());
        asked.unwrap_or(if cfg!(target_os = "macos") { 2 } else { 1 }).clamp(1, 4)
    }

    const FRAME: Duration = Duration::from_millis(16);

    /// Presses arrive here one by one. Asking once per frame which keys are
    /// down would miss those of a fast typist.
    type Keys = Rc<RefCell<VecDeque<(u16, Option<char>)>>>;
    struct Typed(Keys);
    impl InputCallback for Typed {
        fn add_char(&mut self, c: u32) {
            let c = match c {
                // Ctrl and a letter. Those of Tab, Enter and Backspace look the
                // same as these keys, which arrive below.
                // shortcut: so Ctrl+H, I, J and M do nothing in this window.
                8..=10 | 13 => None,
                1..=26 => char::from_u32(c + 0x60),
                // What macOS sends for arrows and the like
                0xF700..=0xF8FF => None,
                _ => char::from_u32(c).filter(|c| !c.is_control()),
            };
            self.0.borrow_mut().extend(c.map(|c| (0, Some(c))));
        }
        fn set_key_state(&mut self, k: Key, down: bool) {
            let code = match k {
                Key::Enter | Key::NumPadEnter => key::ENTER,
                Key::Backspace => key::BACKSPACE,
                Key::Delete => key::DELETE,
                Key::Tab => key::TAB,
                Key::Escape => key::ESC,
                Key::Left => key::LEFT,
                Key::Right => key::RIGHT,
                Key::Up => key::UP,
                Key::Down => key::DOWN,
                Key::Home => key::HOME,
                Key::End => key::END,
                Key::PageUp => key::PAGE_UP,
                Key::PageDown => key::PAGE_DOWN,
                k if (Key::F1 as u16..=Key::F12 as u16).contains(&(k as u16)) => {
                    crate::menu::function_key(k as u16 - Key::F1 as u16 + 1)
                }
                _ => return, // arrives as text
            };
            if down {
                self.0.borrow_mut().push_back((code, (code == key::ENTER).then_some('\n')));
            }
        }
    }

    pub struct Pc {
        window: Window,
        pixels: Vec<u32>,
        size: (i32, i32),
        /// None if the size is fixed
        min: Option<(i32, i32)>,
        /// The last size that `Event::Resize` has told
        asked: (i32, i32),
        scale: i32,
        typed: Keys,
        events: VecDeque<Event>,
        mouse_down: bool,
        right_down: bool,
        mouse: (i16, i16),
        /// Of this process only
        clipboard: String,
        started: Instant,
    }

    impl Pc {
        pub fn open(title: &str, (w, h): (i32, i32), min: Option<(i32, i32)>) -> Result<Self, minifb::Error> {
            let options = WindowOptions { resize: min.is_some(), ..WindowOptions::default() };
            let mut window = Window::new(title, w as usize, h as usize, options)?;
            let typed = Rc::new(RefCell::new(VecDeque::new()));
            window.set_input_callback(Box::new(Typed(typed.clone())));
            Ok(Self {
                window, typed, pixels: vec![0; (w * h * density() * density()) as usize], size: (w, h), min, asked: (w, h),
                scale: density(), events: VecDeque::new(), mouse_down: false, right_down: false, mouse: (-1, -1),
                clipboard: String::new(), started: Instant::now(),
            })
        }
        /// Turn what has happened since the last frame into events.
        fn collect(&mut self) {
            let w = &self.window;
            if !w.is_open() {
                self.events.push_back(Event::Close);
                return;
            }
            let (real_w, real_h) = w.get_size();
            if let Some((min_w, min_h)) = self.min {
                // Not everywhere can the system enforce a smallest size. Below it,
                // the picture is shrunk.
                let size = ((real_w as i32).max(min_w), (real_h as i32).max(min_h));
                if core::mem::replace(&mut self.asked, size) != size {
                    self.events.push_back(Event::Resize { w: size.0 as u16, h: size.1 as u16 });
                }
            }
            let down = |a, b| w.is_key_down(a) || w.is_key_down(b);
            let mut mods = 0;
            for (bit, on) in [
                (SHIFT, down(Key::LeftShift, Key::RightShift)),
                (CTRL, down(Key::LeftCtrl, Key::RightCtrl)
                    || cfg!(target_os = "macos") && down(Key::LeftSuper, Key::RightSuper)),
                (ALT, down(Key::LeftAlt, Key::RightAlt)),
            ] {
                mods |= if on { bit } else { 0 };
            }
            let typed = self.typed.borrow_mut().drain(..).collect::<Vec<_>>();
            self.events.extend(typed.into_iter().map(|(code, ch)| Event::Key { code, ch, mods }));
            if let Some((x, y)) = w.get_mouse_pos(MouseMode::Pass) {
                let inside = x >= 0.0 && y >= 0.0 && x < real_w as f32 && y < real_h as f32;
                let to = |at: f32, size: i32, real: usize| (at * size as f32 / real.max(1) as f32) as i16;
                let (mut x, mut y) = (to(x, self.size.0, real_w), to(y, self.size.1, real_h));
                let (button, right) = (w.get_mouse_down(MouseButton::Left), w.get_mouse_down(MouseButton::Right));
                if !button && !self.mouse_down && !inside {
                    (x, y) = (-1, -1);
                }
                if right && !self.right_down && inside {
                    self.events.push_back(Event::RightDown { x, y });
                }
                self.right_down = right;
                if button != self.mouse_down {
                    self.events.push_back(if button { Event::Down { x, y } } else { Event::Up { x, y } });
                } else if (x, y) != self.mouse {
                    self.events.push_back(if button { Event::Drag { x, y } } else { Event::Hover { x, y } });
                }
                (self.mouse_down, self.mouse) = (button, (x, y));
                if let Some((_, dy)) = w.get_scroll_wheel().filter(|s| s.1 != 0.0) {
                    self.events.push_back(Event::Wheel { by: if dy > 0.0 { -1 } else { 1 }, x, y });
                }
            }
        }
    }

    impl System for Pc {
        fn copy(&mut self, text: &str) -> bool {
            self.clipboard = text.into();
            true
        }
        fn paste(&mut self) -> String {
            self.clipboard.clone()
        }
        fn set_title(&mut self, title: &str) {
            self.window.set_title(title);
        }
        fn set_pointer(&mut self, shape: u64) {
            self.window.set_cursor_style(if shape == shape::TEXT { CursorStyle::Ibeam } else { CursorStyle::Arrow });
        }
    }
    impl Platform for Pc {
        fn size(&self) -> (i32, i32) {
            self.size
        }
        fn resize(&mut self, w: i32, h: i32) {
            self.size = (w, h);
            self.pixels = vec![0; (w * h * self.scale * self.scale) as usize];
        }
        fn canvas(&mut self) -> Canvas<'_> {
            Canvas::scaled(&mut self.pixels, self.size.0, self.size.1, self.scale)
        }
        fn present(&mut self) {
            // Errors here are followed by the window closing.
            let (w, h) = (self.size.0 * self.scale, self.size.1 * self.scale);
            let _ = self.window.update_with_buffer(&self.pixels, w as usize, h as usize);
            self.collect();
        }
        fn event(&mut self, wait_ms: Option<u64>) -> Option<Event> {
            let end = Instant::now() + wait_ms.map_or(FRAME, Duration::from_millis).min(FRAME);
            if self.events.is_empty() {
                std::thread::sleep(end.saturating_duration_since(Instant::now()));
                self.window.update();
                self.collect();
            }
            self.events.pop_front()
        }
        fn now_ms(&self) -> u64 {
            self.started.elapsed().as_millis() as u64
        }
    }
}

#[cfg(not(target_os = "none"))]
#[doc(hidden)]
pub fn launch(id: &'static str, title: &str, size: (i32, i32), min: &[(i32, i32)], content: Content) {
    storage::set_app(id);
    let min = min.first().copied();
    // Set by ./app.sh dev, and by the window process for the one it starts
    if std::env::var_os(dev::CHILD).is_some() {
        return runtime::run(&mut dev::Remote::new(size, min.is_some()), content);
    }
    match pc::Pc::open(title, size, min) {
        Ok(mut window) if std::env::var_os("SEIVA_DEV").is_some() => dev::host(&mut window, min.is_some()),
        Ok(mut window) => runtime::run(&mut window, content),
        Err(e) => {
            eprintln!("cannot open a window: {e}");
            std::process::exit(1);
        }
    }
}
