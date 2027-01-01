//! Installs, updates, repairs and removes applications.
//!
//! Started with a package, it is a wizard; without, a list of what is
//! installed. Packages contain no code that runs during installation: what
//! happens is always the same and can always be undone.
#![cfg_attr(target_os = "none", no_std, no_main)]

// It only makes sense on Cerne; this lets the workspace build elsewhere.
#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod list;
#[cfg(target_os = "none")]
mod store;
#[cfg(target_os = "none")]
mod wizard;

#[cfg(target_os = "none")]
mod start {
    use seiva::prelude::*;
    seiva::app! { id: "installer", title: "Installer", size: (520, 460), content: installer }

    fn installer(ui: &mut Ui) {
        let package = ui.remember(seiva::argument);
        let ready = ui.remember(crate::store::has_disk);
        match package.get() {
            _ if !ready.get() => crate::list::no_disk(ui, move || ready.set(true)),
            path if path.is_empty() => crate::list::screen(ui),
            path => crate::wizard::screen(ui, &path),
        }
    }
}
