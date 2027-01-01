//! Where an application runs.
use crate::{runtime, storage, Content};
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

pub(crate) trait Platform {
    fn size(&self) -> (i32, i32);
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
    use user::ui::Window;

    impl Platform for Window {
        fn size(&self) -> (i32, i32) {
            (self.w, self.h)
        }
        fn canvas(&mut self) -> Canvas<'_> {
            Window::canvas(self)
        }
        fn present(&mut self) {
            Window::present(self);
        }
        fn event(&mut self, wait_ms: Option<u64>) -> Option<Event> {
            Window::event(self, wait_ms.unwrap_or(user::FOREVER))
        }
        fn now_ms(&self) -> u64 {
            user::uptime_ms()
        }
    }
}

#[cfg(target_os = "none")]
#[doc(hidden)]
pub fn launch(id: &'static str, title: &str, w: i32, h: i32, content: Content) {
    storage::set_app(id);
    match user::ui::Window::open(title, w, h) {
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
    use minifb::{InputCallback, Key, MouseButton, MouseMode, Window, WindowOptions};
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
            let c = char::from_u32(c).filter(|c| !c.is_control());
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
        scale: i32,
        typed: Keys,
        events: VecDeque<Event>,
        mouse_down: bool,
        mouse: (i16, i16),
        started: Instant,
    }

    impl Pc {
        pub fn open(title: &str, w: i32, h: i32) -> Result<Self, minifb::Error> {
            let mut window = Window::new(title, w as usize, h as usize, WindowOptions::default())?;
            let typed = Rc::new(RefCell::new(VecDeque::new()));
            window.set_input_callback(Box::new(Typed(typed.clone())));
            Ok(Self {
                window, typed, pixels: vec![0; (w * h * density() * density()) as usize], size: (w, h), scale: density(), events: VecDeque::new(),
                mouse_down: false, mouse: (0, 0), started: Instant::now(),
            })
        }
        /// Turn what has happened since the last frame into events.
        fn collect(&mut self) {
            let w = &self.window;
            if !w.is_open() {
                self.events.push_back(Event::Close);
                return;
            }
            let down = |a, b| w.is_key_down(a) || w.is_key_down(b);
            let mut mods = 0;
            for (bit, on) in [
                (SHIFT, down(Key::LeftShift, Key::RightShift)),
                (CTRL, down(Key::LeftCtrl, Key::RightCtrl)),
                (ALT, down(Key::LeftAlt, Key::RightAlt)),
            ] {
                mods |= if on { bit } else { 0 };
            }
            let typed = self.typed.borrow_mut().drain(..).collect::<Vec<_>>();
            self.events.extend(typed.into_iter().map(|(code, ch)| Event::Key { code, ch, mods }));
            if let Some((x, y)) = w.get_mouse_pos(MouseMode::Pass) {
                let (x, y) = (x as i16, y as i16);
                let button = w.get_mouse_down(MouseButton::Left);
                if button != self.mouse_down {
                    self.events.push_back(if button { Event::Down { x, y } } else { Event::Up { x, y } });
                } else if button && (x, y) != self.mouse {
                    self.events.push_back(Event::Drag { x, y });
                }
                (self.mouse_down, self.mouse) = (button, (x, y));
                if let Some((_, dy)) = w.get_scroll_wheel().filter(|s| s.1 != 0.0) {
                    self.events.push_back(Event::Wheel { by: if dy > 0.0 { -1 } else { 1 }, x, y });
                }
            }
        }
    }

    impl Platform for Pc {
        fn size(&self) -> (i32, i32) {
            self.size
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
pub fn launch(id: &'static str, title: &str, w: i32, h: i32, content: Content) {
    storage::set_app(id);
    // Set by ./app.sh dev, and by the window process for the one it starts
    if std::env::var_os(dev::CHILD).is_some() {
        return runtime::run(&mut dev::Remote::new(w, h), content);
    }
    match pc::Pc::open(title, w, h) {
        Ok(mut window) if std::env::var_os("SEIVA_DEV").is_some() => dev::host(&mut window),
        Ok(mut window) => runtime::run(&mut window, content),
        Err(e) => {
            eprintln!("cannot open a window: {e}");
            std::process::exit(1);
        }
    }
}
