//! Installs, updates and removes applications. Packages come from a disc in
//! the CD drive, made with `./app.sh package`.
#![cfg_attr(target_os = "none", no_std, no_main)]

// It only makes sense on Cerne; this lets the workspace build elsewhere.
#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod store;

#[cfg(target_os = "none")]
mod screen {
    use crate::store::{self, App, Disc};
    use seiva::prelude::*;

    seiva::app! { id: "installer", title: "Installer", size: (520, 460), content: installer }

    fn installer(ui: &mut Ui) {
        let disk = ui.remember(store::has_disk);
        let apps = ui.remember(store::installed);
        let disc = ui.remember(|| Disc::Empty);
        // (went well, text) of the last action
        let result = ui.remember(|| None::<(bool, String)>);

        // Notice when a disc is inserted or taken out.
        let size = ui.remember(|| 0);
        let look = move || {
            let now = store::disc_size();
            if size.get() != now {
                size.set(now);
                disc.set(store::read_disc());
                result.set(None);
            }
        };
        ui.launched_effect((), look);
        ui.every(1500, look);

        let finish = move |r: Result<String, String>| {
            result.set(Some(match r {
                Ok(text) => (true, text),
                Err(text) => (false, text),
            }));
            apps.set(store::installed());
            disk.set(store::has_disk());
        };

        ui.column(Modifier::new().fill().padding(16).gap(10), |ui| {
            ui.title("Applications");
            if !disk.get() {
                no_disk(ui, finish);
                message(ui, &result.get());
                return;
            }
            let card = Modifier::new().fill_width().padding(12).gap(8).background(theme::FIELD).border(theme::LINE);
            ui.column(card, |ui| match disc.get() {
                Disc::Empty => {
                    ui.text("There is no disc in the CD drive.");
                    let hint = "Insert an application's .iso file with the menu of your virtual machine.";
                    ui.text_with(Modifier::new().color(theme::FAINT), hint);
                }
                Disc::Unusable(why) => ui.text_with(Modifier::new().color(theme::DANGER), why),
                Disc::Package(new) => offer(ui, new, &apps.get(), finish),
            });
            message(ui, &result.get());

            ui.text_with(Modifier::new().color(theme::FAINT), "Installed");
            ui.divider();
            ui.scroll_column(Modifier::new().fill_width().weight(1).gap(6), |ui| {
                if apps.with(Vec::is_empty) {
                    ui.text("Nothing yet.");
                }
                for app in apps.get() {
                    ui.key(app.id.clone(), |ui| installed(ui, app, finish));
                }
            });
        });
    }

    fn message(ui: &mut Ui, result: &Option<(bool, String)>) {
        if let Some((good, text)) = result {
            let color = if *good { theme::ACCENT } else { theme::DANGER };
            ui.text_with(Modifier::new().color(color), &**text);
        }
    }

    /// A new virtual machine has an empty disk.
    fn no_disk(ui: &mut Ui, finish: impl Fn(Result<String, String>) + Copy + 'static) {
        ui.text("There is no disk to install to yet.");
        match store::first_disk() {
            None => ui.text("This computer has no hard disk that Cerne can use. It has to be an IDE disk."),
            Some((name, mib)) => {
                ui.text(format!("Cerne can set up {name} ({mib} MiB) if it is empty. Disks with anything on them are refused."));
                ui.row(Modifier::new(), |ui| {
                    ui.button("Set up the disk", move || {
                        finish(store::prepare(&name).map(|_| "The disk is ready.".into()))
                    });
                });
            }
        }
    }

    /// What is on the disc, next to what is installed
    fn offer(ui: &mut Ui, new: App, apps: &[App], finish: impl Fn(Result<String, String>) + Copy + 'static) {
        ui.text_with(Modifier::new().scale(2), &*new.name);
        ui.text(format!("Version {}", new.version));
        if !new.summary.is_empty() {
            ui.text_with(Modifier::new().color(theme::FAINT), &*new.summary);
        }
        let old = apps.iter().find(|a| a.id == new.id);
        let label = match old {
            None => "Install".to_string(),
            Some(old) if old.version == new.version => "Install again".into(),
            Some(old) => format!("Replace version {}", old.version),
        };
        ui.text_with(
            Modifier::new().color(theme::FAINT),
            "Cerne has no permissions yet: an application can read and change all files. Install only what you trust.",
        );
        ui.row(Modifier::new(), |ui| {
            ui.button(label, move || {
                finish(store::install().map(|m| format!("{} {} is installed. It is in the Apps menu.", m.name, m.version)))
            });
        });
    }

    fn installed(ui: &mut Ui, app: App, finish: impl Fn(Result<String, String>) + Copy + 'static) {
        let sure = ui.remember(|| false);
        ui.row(Modifier::new().fill_width().gap(8).align(Align::Center), |ui| {
            ui.text_with(Modifier::new().weight(1), format!("{}  {}", app.name, app.version));
            let id = app.id.clone();
            if sure.get() {
                ui.outlined_button("Keep", move || sure.set(false));
                ui.button("Really remove", move || {
                    sure.set(false);
                    finish(store::remove(&id).map(|_| format!("{} was removed. Its data is kept.", app.name)));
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
}
