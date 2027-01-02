//! What is installed, and setting up the disk of a new machine
use crate::store::{self, App};
use seiva::prelude::*;

/// (went well, text)
type Message = Option<(bool, String)>;

pub fn message(ui: &mut Ui, m: &Message) {
    if let Some((good, text)) = m {
        ui.text_with(Modifier::new().color(if *good { theme::ACCENT } else { theme::DANGER }), &**text);
    }
}

/// A new virtual machine has an empty disk.
pub fn no_disk(ui: &mut Ui, done: impl Fn() + Copy + 'static) {
    let result = ui.remember(|| None::<(bool, String)>);
    ui.column(Modifier::new().fill().padding(20).gap(12), |ui| {
        ui.title("Set up the disk");
        ui.text("Applications need a disk, and there is none in use yet.");
        match store::first_disk() {
            None => ui.text("This computer has no hard disk that Cerne can use. It has to be an IDE disk."),
            Some((name, mib)) => {
                ui.text(format!("Cerne can set up {name} ({mib} MiB) if it is empty. Disks with anything on them are refused."));
                ui.row(Modifier::new(), |ui| {
                    ui.button("Set up the disk", move || match store::prepare(&name) {
                        Ok(()) => done(),
                        Err(e) => result.set(Some((false, e))),
                    });
                });
            }
        }
        message(ui, &result.get());
    });
}

pub fn screen(ui: &mut Ui) {
    let apps = ui.remember(store::installed);
    let disc = ui.remember(|| user::disc_size() > 0);
    let result = ui.remember(|| None::<(bool, String)>);
    // Notice discs, and what wizards have done in the meantime.
    ui.every(1500, move || {
        let (now, list) = (user::disc_size() > 0, store::installed());
        if disc.get() != now {
            disc.set(now);
        }
        let same = |a: &App, b: &App| (&a.manifest, a.key) == (&b.manifest, b.key);
        if apps.with(|old| old.len() != list.len() || !old.iter().zip(&list).all(|(a, b)| same(a, b))) {
            apps.set(list);
        }
    });
    let finish = move |r: Result<String, String>| {
        result.set(Some(match r {
            Ok(text) => (true, text),
            Err(text) => (false, text),
        }));
        apps.set(store::installed());
    };

    ui.column(Modifier::new().fill().padding(20).gap(10), |ui| {
        ui.title("Applications");
        ui.row(Modifier::new().fill_width().gap(12).align(Align::Center), |ui| {
            if disc.get() {
                ui.text_with(Modifier::new().weight(1), "There is a disc in the CD drive.");
                ui.button("Install from disc", move || {
                    if let Err(e) = store::open_wizard(store::DISC) {
                        finish(Err(e));
                    }
                });
            } else {
                let hint = "To install something, open a .cerne package in Files, or insert a disc with one.";
                ui.text_with(Modifier::new().weight(1).color(theme::FAINT), hint);
            }
        });
        message(ui, &result.get());
        ui.divider();
        ui.scroll_column(Modifier::new().fill_width().weight(1).gap(6), |ui| {
            if apps.with(Vec::is_empty) {
                ui.text("Nothing is installed yet.");
            }
            for app in apps.get() {
                ui.key(app.manifest.id.clone(), |ui| entry(ui, app, finish));
            }
        });
    });
}

fn entry(ui: &mut Ui, app: App, finish: impl Fn(Result<String, String>) + Copy + 'static) {
    let sure = ui.remember(|| false);
    let m = app.manifest;
    ui.row(Modifier::new().fill_width().gap(8).align(Align::Center), |ui| {
        ui.column(Modifier::new().weight(1), |ui| {
            ui.text(format!("{}  {}", m.name, m.version));
            let publisher = if m.publisher.is_empty() { "No publisher given" } else { &*m.publisher };
            let key = app.key.map_or("not signed".to_string(), |k| format!("key {}", package::fingerprint(&k)));
            ui.text_with(Modifier::new().color(theme::FAINT), format!("{publisher}\n{key}"));
        });
        let id = m.id.clone();
        if sure.get() {
            ui.outlined_button("Keep", move || sure.set(false));
            ui.button("Really remove", move || {
                sure.set(false);
                finish(store::remove(&id).map(|_| format!("{} was removed. Its data is kept.", m.name)));
            });
        } else {
            ui.outlined_button("Open", move || {
                if let Err(e) = store::start(&id) {
                    finish(Err(e));
                }
            });
            ui.outlined_button("Remove", move || sure.set(true));
        }
    });
}
