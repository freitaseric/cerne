//! Seiva: declarative user interfaces, in the style of Jetpack Compose.
//!
//! An application is a function that describes the whole window for the current
//! state. When state changes, the function runs again ("recomposition") and
//! the window is updated. There are no widgets to keep in sync by hand.
//!
//! ```ignore
//! #![cfg_attr(target_os = "none", no_std, no_main)]
//! use seiva::prelude::*;
//!
//! seiva::app! { id: "contador", title: "Contador", size: (240, 120), content: contador }
//!
//! fn contador(ui: &mut Ui) {
//!     let n = ui.remember(|| 0);
//!     ui.column(Modifier::new().padding(16).gap(8), |ui| {
//!         ui.text(format!("Cliques: {}", n.get()));
//!         ui.button("Somar", move || n.update(|n| *n += 1));
//!     });
//! }
//! ```
//!
//! The same source runs on Cerne and, for development, on Linux, Windows and
//! macOS. Unlike Compose, every recomposition runs the whole function.
#![cfg_attr(target_os = "none", no_std)]

#[doc(hidden)]
pub extern crate alloc;

mod document;
pub mod easing;
mod image;
mod layout;
mod material;
mod menu;
mod modifier;
mod platform;
mod runtime;
mod saved;
mod state;
pub mod storage;
mod theming;
mod ui;

pub use document::{Document, Edit};
pub use image::Image;
pub use menu::Menu;
pub use modifier::{Align, Arrange, Modifier};
#[doc(hidden)]
pub use platform::launch;
#[cfg(target_os = "none")]
#[doc(hidden)]
pub use user;
pub use runtime::{Content, TestWindow};
#[cfg(target_os = "none")]
#[doc(hidden)]
pub use platform::set_argument;
pub use platform::{argument, edit, quit};
pub use state::State;
pub use saved::Saved;
pub use theming::Theme;
pub use easing::Easing;
pub use canvas::{key, mix, rect, Canvas, Rect, Symbol, ICONS};
pub use picture;
pub use ui::Ui;

/// What text can look like, for `Modifier::style`
pub mod style {
    pub use canvas::{Face, Style, BODY, CAPTION, HEADING, MONO, STRONG, TITLE};
}

/// Colors of the default theme. To follow the theme in use, see `Ui::theme`.
pub mod theme {
    pub use canvas::color::{ACCENT, DANGER, FAINT, INK, LINE, PANEL, PAPER, SELECTED};
    pub const ON_ACCENT: u32 = 0xFFFFFF;
    pub const FIELD: u32 = 0xFFFFFF;
}

pub mod prelude {
    pub use crate::{easing, storage, style, theme, Align, Arrange, Document, Edit, Image, Menu, Modifier, Saved, State, Theme, Ui};
    pub use crate::{key, mix, rect, Canvas, Rect, Symbol};
    pub use alloc::{boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
    extern crate alloc;
}

/// Define the application. `id` names the place where `storage` keeps its
/// files; use the same as in cerne.txt. With `min_size: (w, h)` after `size`,
/// the window can be resized, but not below that.
#[macro_export]
macro_rules! app {
    (id: $id:expr, title: $title:expr, size: ($w:expr, $h:expr), $(min_size: ($mw:expr, $mh:expr),)? content: $content:path $(,)?) => {
        #[cfg(target_os = "none")]
        #[no_mangle]
        extern "C" fn _start(args: *const u8, len: usize) -> ! {
            $crate::set_argument(unsafe { core::slice::from_raw_parts(args, len) });
            $crate::launch($id, $title, ($w, $h), &[$(($mw, $mh))?], $content);
            $crate::user::exit(0)
        }
        #[cfg(not(target_os = "none"))]
        fn main() {
            $crate::launch($id, $title, ($w, $h), &[$(($mw, $mh))?], $content);
        }
    };
}
