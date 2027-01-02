//! Step by step through one package
extern crate alloc;

use crate::store::{self, App, Installation};
use alloc::rc::Rc;
use package::{ed25519::Key, fingerprint, Manifest};
use seiva::prelude::*;

#[derive(Clone)]
struct Offer {
    /// Shared, because every recomposition copies the offer
    data: Rc<Vec<u8>>,
    new: Manifest,
    key: Key,
    license: String,
    old: Option<App>,
}

#[derive(Clone, PartialEq)]
enum Page {
    Welcome,
    /// The application is there already, in this or a newer version.
    Maintain,
    /// It is there already, signed with another key.
    Stranger,
    License,
    Options,
    Working,
    Done,
    Removed,
    /// The installation did not happen.
    Failed(String),
    /// Something else went wrong: (title, explanation)
    Problem(&'static str, String),
}

pub fn screen(ui: &mut Ui, path: &str) {
    let path = path.to_string();
    let offer = ui.remember(move || load(&path));
    match offer.get() {
        Ok(offer) => steps(ui, offer),
        Err((title, why)) => frame(ui, title, |ui| ui.text(why), |ui| ui.button("Close", seiva::quit)),
    }
}

/// What the package offers, or a title and why it is not installed
fn load(path: &str) -> Result<Offer, (&'static str, String)> {
    let data = store::read_package(path).map_err(|e| ("There is no package", e))?;
    let p = package::parse(&data).map_err(|e| ("Package refused", e))?;
    let (new, key, license) = (p.manifest, *p.key, flow(p.license.trim()));
    Ok(Offer { old: store::find(&new.id), new, key, license, data: Rc::new(data) })
}

/// Undo fixed line breaks, which look bad in a window of another width. A line
/// that is short was meant to end there.
fn flow(text: &str) -> String {
    let mut out = String::new();
    let mut joining = false;
    for line in text.lines().map(str::trim_end) {
        if !out.is_empty() {
            out.push(if joining && !line.is_empty() && !line.starts_with([' ', '-', '*']) { ' ' } else { '\n' });
        }
        out.push_str(line);
        joining = line.chars().count() > 50;
    }
    out
}

/// Title, content, and buttons at the bottom right
fn frame(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui), buttons: impl FnOnce(&mut Ui)) {
    ui.window_title(format!("{title} - Installer"));
    ui.column(Modifier::new().fill(), |ui| {
        ui.column(Modifier::new().fill_width().padding(20).background(theme::FIELD), |ui| ui.title(title));
        ui.divider();
        ui.column(Modifier::new().fill_width().weight(1).padding(20).gap(12), content);
        ui.divider();
        let bar = Modifier::new().fill_width().padding(12).gap(8).background(theme::PANEL);
        ui.row(bar, |ui| {
            ui.spacer();
            buttons(ui);
        });
    });
}

fn steps(ui: &mut Ui, offer: Offer) {
    let Offer { data, new, key, license, old } = offer;
    let first = match &old {
        Some(old) if old.is_from_another(&key) => Page::Stranger,
        Some(old) if !new.is_newer_than(&old.manifest) => Page::Maintain,
        _ => Page::Welcome,
    };
    let page = ui.remember(|| first);
    // The application of another publisher was removed, to make room for this one.
    let made_room = ui.remember(|| false);
    let old = old.filter(|_| !made_room.get());
    let accepted = ui.remember(|| false);
    let in_menu = ui.remember(|| true);
    let open_now = ui.remember(|| true);
    let work = ui.remember(|| None::<Installation>);
    let progress = ui.remember(|| (0, 1));

    let size = package::parse_unchecked(&data).program.len().div_ceil(1024);
    let after_welcome = if license.is_empty() { Page::Options } else { Page::License };
    let install = move || match Installation::begin(data.clone(), in_menu.get()) {
        Ok(i) => {
            work.set(Some(i));
            page.set(Page::Working);
        }
        Err(e) => page.set(Page::Failed(e)),
    };
    let name = new.name.clone();

    match page.get() {
        Page::Welcome => frame(
            ui,
            &format!("Install {name}"),
            |ui| {
                facts(ui, &new, &key);
                ui.text(match &old {
                    None => "Anyone can write any publisher into a package. Only the key cannot be imitated: compare it with the one that the publisher shows you.",
                    Some(App { key: Some(_), .. }) => "The key is that of the installed version, so this is from the same publisher.",
                    Some(_) => "The installed version is not signed, so Cerne cannot tell whether this is from the same publisher. Of later updates, it can.",
                });
                if let Some(old) = &old {
                    ui.text(format!("This replaces version {}. Your data stays.", old.manifest.version));
                }
                let warning = "Cerne has no permissions yet: an application can read and change all files. Install only what you trust.";
                ui.text_with(Modifier::new().color(theme::DANGER), warning);
            },
            |ui| {
                ui.outlined_button("Cancel", seiva::quit);
                ui.button("Next", move || page.set(after_welcome.clone()));
            },
        ),
        Page::Stranger => {
            let old = old.expect("only for installed applications");
            frame(
                ui,
                "Another publisher",
                |ui| {
                    ui.text(format!("{name} is installed already, and this package is signed with another key. It can be a fake, so it does not replace the installed version."));
                    for (what, m, key) in [("Installed", &old.manifest, old.key.as_ref()), ("This package", &new, Some(&key))] {
                        ui.column(Modifier::new(), |ui| {
                            ui.text(format!("{what}: version {}", m.version));
                            publisher(ui, m, key);
                        });
                    }
                    let way = "If you trust this package, remove the installed version first. Its data is kept, and the new one can read it.";
                    ui.text_with(Modifier::new().color(theme::DANGER), way);
                },
                |ui| {
                    ui.outlined_button("Cancel", seiva::quit);
                    let id = new.id.clone();
                    ui.outlined_button("Remove installed version", move || match store::remove(&id) {
                        Ok(()) => {
                            made_room.set(true);
                            page.set(Page::Welcome);
                        }
                        Err(e) => page.set(Page::Problem("Not removed", e)),
                    });
                },
            )
        }
        Page::Maintain => {
            let signed = old.as_ref().is_some_and(|o| o.key.is_some());
            let old = old.expect("only for installed applications").manifest;
            let same = old.version == new.version;
            frame(
                ui,
                &format!("{name} is installed"),
                |ui| {
                    facts(ui, &new, &key);
                    if !signed {
                        ui.text("The installed version is not signed, so Cerne cannot tell whether this package is from the same publisher.");
                    }
                    ui.text(if same {
                        "This version is installed already. You can install it again, to repair it, or remove it.".to_string()
                    } else {
                        format!("Version {} is installed, which is newer than this package.", old.version)
                    });
                },
                |ui| {
                    ui.outlined_button("Cancel", seiva::quit);
                    let id = new.id.clone();
                    ui.outlined_button("Remove", move || {
                        page.set(store::remove(&id).map_or_else(|e| Page::Problem("Not removed", e), |_| Page::Removed))
                    });
                    if same {
                        ui.button("Repair", install);
                    }
                },
            )
        }
        Page::License => frame(
            ui,
            "License",
            |ui| {
                let paper = Modifier::new().fill_width().weight(1).padding(10).background(theme::FIELD).border(theme::LINE);
                ui.scroll_column(paper, |ui| ui.text(license));
                ui.checkbox("I accept these terms", accepted.get(), move |a| accepted.set(a));
            },
            |ui| {
                ui.outlined_button("Back", move || page.set(Page::Welcome));
                ui.outlined_button("Cancel", seiva::quit);
                if accepted.get() {
                    ui.button("Next", move || page.set(Page::Options));
                } else {
                    ui.disabled_button("Next");
                }
            },
        ),
        Page::Options => frame(
            ui,
            "Options",
            |ui| {
                ui.checkbox("Show in the Apps menu", in_menu.get(), move |on| in_menu.set(on));
                ui.text_with(Modifier::new().color(theme::FAINT), format!("It goes to /disk/apps/{} and takes {size} KiB.", new.id));
            },
            |ui| {
                ui.outlined_button("Cancel", seiva::quit);
                ui.button("Install", install);
            },
        ),
        Page::Working => {
            // A little at a time, so that the window stays alive.
            ui.every(1, move || match work.update(|w| w.as_mut().map_or(Ok((0, 1)), Installation::step)) {
                Ok((done, total)) if done == total => {
                    work.set(None);
                    page.set(Page::Done);
                }
                Ok(p) => progress.set(p),
                Err(e) => {
                    work.set(None);
                    page.set(Page::Failed(e));
                }
            });
            let (done, total) = progress.get();
            frame(
                ui,
                &format!("Installing {name}"),
                |ui| {
                    ui.progress(done as u32, total as u32);
                    ui.text(format!("{} of {} KiB", done / 1024, total / 1024));
                },
                |ui| {
                    ui.outlined_button("Cancel", move || {
                        work.set(None); // undoes everything
                        page.set(Page::Failed("You cancelled the installation.".into()));
                    })
                },
            )
        }
        Page::Done => frame(
            ui,
            "Done",
            |ui| {
                ui.text(format!("{name} {} is installed.", new.version));
                ui.checkbox(format!("Open {name} now"), open_now.get(), move |on| open_now.set(on));
            },
            |ui| {
                let id = new.id.clone();
                ui.button("Finish", move || match open_now.get().then(|| store::start(&id)) {
                    Some(Err(e)) => page.set(Page::Problem("Installed, but it does not start", e)),
                    _ => seiva::quit(),
                })
            },
        ),
        Page::Removed => frame(
            ui,
            "Removed",
            |ui| ui.text(format!("{name} was removed. Its data is kept in /disk/data/{}.", new.id)),
            |ui| ui.button("Close", seiva::quit),
        ),
        Page::Problem(title, why) => frame(ui, title, |ui| ui.text(why), |ui| ui.button("Close", seiva::quit)),
        Page::Failed(why) => frame(
            ui,
            "Not installed",
            |ui| {
                ui.text(why);
                ui.text(match &old {
                    Some(old) => format!("Version {} is still there and works as before.", old.manifest.version),
                    None if made_room.get() => "The version from the other publisher was removed before. Its data is kept.".to_string(),
                    None => "Nothing was changed.".to_string(),
                });
            },
            |ui| ui.button("Close", seiva::quit),
        ),
    }
}

/// Who made it, as they say, and the key that proves that it was always the same
fn publisher(ui: &mut Ui, m: &Manifest, key: Option<&Key>) {
    let claim = if m.publisher.is_empty() { "none given" } else { &*m.publisher };
    ui.text(format!("Publisher: {claim}"));
    ui.text(format!("Key: {}", key.map_or("none".to_string(), fingerprint)));
}
fn facts(ui: &mut Ui, m: &Manifest, key: &Key) {
    ui.column(Modifier::new(), |ui| {
        ui.text(format!("Version {}", m.version));
        publisher(ui, m, Some(key));
    });
    if !m.summary.is_empty() {
        ui.text(&*m.summary);
    }
}
