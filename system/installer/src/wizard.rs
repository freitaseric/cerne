//! Step by step through one package
extern crate alloc;

use crate::store::{self, App, Installation};
use alloc::rc::Rc;
use package::Manifest;
use seiva::prelude::*;

#[derive(Clone)]
struct Offer {
    /// Shared, because every recomposition copies the offer
    data: Rc<Vec<u8>>,
    new: Manifest,
    license: String,
    old: Option<App>,
}

#[derive(Clone, PartialEq)]
enum Page {
    Welcome,
    /// The application is there already, in this or a newer version.
    Maintain,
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
        Err(why) => frame(ui, "This cannot be installed", |ui| ui.text(why), |ui| ui.button("Close", seiva::quit)),
    }
}

fn load(path: &str) -> Result<Offer, String> {
    let data = store::read_package(path)?;
    let p = package::parse_unchecked(&data);
    let (new, license) = (p.manifest, flow(p.license.trim()));
    Ok(Offer { old: store::find(&new.id), new, license, data: Rc::new(data) })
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
    let Offer { data, new, license, old } = offer;
    let current = old.as_ref().is_some_and(|o| !new.is_newer_than(&o.manifest));
    let page = ui.remember(|| if current { Page::Maintain } else { Page::Welcome });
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
                facts(ui, &new);
                if let Some(old) = &old {
                    ui.text(format!("This replaces version {}. Your data stays.", old.manifest.version));
                }
                let warning = "Cerne has no permissions yet: an application can read and change all files, and nothing proves who made this package. Install only what you trust.";
                ui.text_with(Modifier::new().color(theme::DANGER), warning);
            },
            |ui| {
                ui.outlined_button("Cancel", seiva::quit);
                ui.button("Next", move || page.set(after_welcome.clone()));
            },
        ),
        Page::Maintain => {
            let old = old.expect("only for installed applications").manifest;
            let same = old.version == new.version;
            frame(
                ui,
                &format!("{name} is installed"),
                |ui| {
                    facts(ui, &new);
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
                    None => "Nothing was changed.".to_string(),
                });
            },
            |ui| ui.button("Close", seiva::quit),
        ),
    }
}

fn facts(ui: &mut Ui, m: &Manifest) {
    ui.text(format!("Version {}", m.version));
    if !m.publisher.is_empty() {
        ui.text(format!("Publisher: {} (not verified)", m.publisher));
    }
    if !m.summary.is_empty() {
        ui.text(&*m.summary);
    }
}
