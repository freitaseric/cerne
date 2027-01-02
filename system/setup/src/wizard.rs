//! Step by step. Nothing is written before the last button, `Erase and install`.
use crate::disks::{self, Disk, Status};
use seiva::prelude::*;

#[derive(Clone, PartialEq)]
enum Page {
    Welcome,
    Disks,
    Confirm,
    Working,
    Done,
    Impossible(&'static str),
    /// Nothing was written: why
    Refused(String),
    /// The installation broke off: disk and error
    Failed(String),
}

/// Title, content, and buttons at the bottom right
fn frame(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui), buttons: impl FnOnce(&mut Ui)) {
    ui.window_title(title);
    ui.column(Modifier::new().fill(), |ui| {
        ui.column(Modifier::new().fill_width().padding(20).background(theme::FIELD), |ui| ui.title(title));
        ui.divider();
        ui.scroll_column(Modifier::new().fill_width().weight(1).padding(20).gap(12), content);
        ui.divider();
        let bar = Modifier::new().fill_width().padding(12).gap(8).background(theme::PANEL);
        ui.row(bar, |ui| {
            ui.spacer();
            buttons(ui);
        });
    });
}

fn danger(ui: &mut Ui, text: impl Into<String>) {
    ui.text_with(Modifier::new().color(theme::DANGER), text);
}

pub fn screen(ui: &mut Ui) {
    let page = ui.remember(|| match disks::status() {
        Status::Impossible(why) => Page::Impossible(why),
        // This window was closed, or its desktop ended; the kernel goes on.
        Status::Writing(..) => Page::Working,
        _ => Page::Welcome,
    });
    let all = ui.remember(Vec::<Disk>::new);
    let chosen = ui.remember(|| None::<Disk>);
    let typed = ui.remember(String::new);
    let progress = ui.remember(|| (0, 1));

    let list = move || {
        chosen.set(None);
        all.set(disks::all());
        page.set(Page::Disks);
    };
    let name = chosen.with(|d| d.as_ref().map_or(String::new(), |d| d.name.clone()));

    match page.get() {
        Page::Welcome => frame(
            ui,
            "Install Cerne",
            |ui| {
                ui.text("This installs Cerne on a disk of this computer. Afterwards it starts from there, without this medium.");
                ui.text("Cerne takes a whole disk. Everything that is on that disk now will be lost, including other systems.");
                ui.text("You can cancel until the installation begins. No disk is changed before that.");
            },
            |ui| {
                ui.outlined_button("Cancel", seiva::quit);
                ui.button("Next", list);
            },
        ),
        Page::Disks => frame(
            ui,
            "Choose a disk",
            |ui| {
                if all.with(Vec::is_empty) {
                    ui.text("This computer has no disk that Cerne can use. It has to be an NVMe, SATA or IDE disk.");
                }
                for disk in all.get() {
                    let is_chosen = chosen.with(|c| c.as_ref().is_some_and(|c| c.name == disk.name));
                    ui.key(disk.name.clone(), |ui| entry(ui, disk, is_chosen, move |d| chosen.set(Some(d))));
                }
            },
            |ui| {
                ui.outlined_button("Cancel", seiva::quit);
                ui.outlined_button("Back", move || page.set(Page::Welcome));
                if chosen.with(Option::is_some) {
                    ui.button("Next", move || {
                        typed.set(String::new());
                        page.set(Page::Confirm);
                    });
                } else {
                    ui.disabled_button("Next");
                }
            },
        ),
        Page::Confirm => {
            let install = {
                let name = name.clone();
                move || match disks::install(&name) {
                    Ok(()) => {
                        progress.set((0, 1));
                        page.set(Page::Working);
                    }
                    Err(why) => page.set(Page::Refused(why)),
                }
            };
            frame(
                ui,
                &format!("Erase {name}?"),
                |ui| {
                    if let Some(disk) = chosen.get() {
                        let found = disk.contents.as_ref().map_or("", |c| &c.summary);
                        ui.text(format!("{name}, {}. {found}", disk.size));
                        danger(ui, format!("Everything on {name} will be erased. This cannot be undone."));
                        if disk.contents.is_some_and(|c| c.is_cerne) {
                            danger(ui, "Cerne is on this disk already. Its files and applications will be erased, too; installing again does not keep them.");
                        }
                    }
                    ui.text(format!("To go on, type the name of the disk: {name}"));
                    ui.text_field(Modifier::new().width(200).autofocus(), &typed.get(), "", move |t| typed.set(t));
                },
                |ui| {
                    ui.outlined_button("Cancel", seiva::quit);
                    ui.outlined_button("Back", list);
                    if typed.with(|t| t.trim() == name) {
                        ui.button("Erase and install", install);
                    } else {
                        ui.disabled_button("Erase and install");
                    }
                },
            )
        }
        Page::Working => {
            ui.on_close(|| {}); // it could not be stopped
            ui.every(250, move || match disks::status() {
                Status::Writing(done, total) => progress.set((done, total)),
                Status::Failed(what) => page.set(Page::Failed(what)),
                _ => page.set(Page::Done),
            });
            let (done, total) = progress.get();
            frame(
                ui,
                "Installing Cerne",
                |ui| {
                    ui.progress(done, total);
                    ui.text(if done < total / 2 { "Copying the system..." } else { "Checking what was written..." });
                    ui.text("Do not turn the computer off. If it happens anyway, start from the medium and install again.");
                },
                |_| {},
            )
        }
        Page::Done => frame(
            ui,
            "Cerne is installed",
            |ui| {
                ui.text("Remove the installation medium and restart the computer. Cerne starts from the disk then.");
                let hint = "If another system starts, or none, choose the disk in the computer's boot menu or UEFI settings. Secure Boot has to be off.";
                ui.text_with(Modifier::new().color(theme::FAINT), hint);
            },
            |ui| {
                ui.outlined_button("Close", seiva::quit);
                ui.button("Restart", || {
                    let _ = user::power(user::Power::Restart);
                });
            },
        ),
        Page::Impossible(why) => {
            frame(ui, "Cerne cannot be installed now", |ui| ui.text(why), |ui| ui.button("Close", seiva::quit))
        }
        Page::Refused(why) => frame(
            ui,
            "Not installed",
            |ui| {
                ui.text(why);
                ui.text("Nothing was written to the disk.");
            },
            |ui| {
                ui.outlined_button("Close", seiva::quit);
                ui.button("Choose a disk", list);
            },
        ),
        Page::Failed(what) => frame(
            ui,
            "The installation failed",
            |ui| {
                danger(ui, what);
                ui.text("The disk did not take or keep what was written to it. What was on it is lost, and it cannot be started from.");
                ui.text("Try again. If it fails once more, the disk or its cable is probably defective; use another disk.");
            },
            |ui| {
                ui.outlined_button("Close", seiva::quit);
                ui.button("Try again", list);
            },
        ),
    }
}

fn entry(ui: &mut Ui, disk: Disk, is_chosen: bool, choose: impl Fn(Disk) + 'static) {
    let title = format!("{}, {}", disk.name, disk.size);
    let faint = || Modifier::new().color(theme::FAINT).padding_xy(30, 0);
    let (contents, problem) = (disk.contents.clone(), disk.problem.clone());
    ui.column(Modifier::new().fill_width().gap(2), |ui| {
        if problem.is_some() {
            ui.text_with(faint(), title);
        } else {
            ui.radio(title, is_chosen, move || choose(disk.clone()));
        }
        ui.text_with(faint(), contents.map_or("Its contents are not known".into(), |c| c.summary));
        if let Some(problem) = problem {
            ui.text_with(faint(), problem);
        }
    });
}
