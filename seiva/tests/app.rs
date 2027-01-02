//! What an application has besides text and controls: menus, shortcuts, a
//! window of any size, long lists, dialogs and pictures.
use abi::gui::Event;
use canvas::key;
use seiva::prelude::*;
use seiva::TestWindow;

fn notes(ui: &mut Ui) {
    let d = ui.remember(|| Document::new("text"));
    let (log, asking, theme) = (ui.remember(String::new), ui.remember(|| 0), ui.remember(|| 0));
    let say = move |what: &str| log.update(|l| *l += what);
    ui.window_title(format!("notes{}", log.with(String::len)));
    ui.on_close(move || asking.set(1));
    ui.on_settings_changed(move || theme.update(|t| *t += 1));
    ui.menu("File", |m| {
        m.item("Save", "Ctrl+S", move || say("S"));
        m.separator();
        m.disabled_item("Print", "Ctrl+P");
        m.item("Quit", "", seiva::quit);
    });
    ui.menu("Edit", |m| m.item("Undo", "Ctrl+Z", || seiva::edit(Edit::Undo)));
    ui.shortcut("F2", move || say("2"));
    ui.shortcut("x", move || say("x"));
    ui.stack(Modifier::new().fill(), |ui| {
        let edit = Modifier::new().fill_width().height(60).autofocus().context_menu(move |m| {
            if d.with(|d| d.selection().is_empty()) {
                m.disabled_item("Copy", "Ctrl+C");
            } else {
                m.item("Copy", "Ctrl+C", || seiva::edit(Edit::Copy));
            }
            m.item("All", "", || seiva::edit(Edit::SelectAll));
        });
        ui.column(Modifier::new().fill(), |ui| {
            ui.text_area(edit, d, "");
            ui.text(format!("{} {}", log.get(), theme.get()));
            ui.button("name", move || asking.set(2));
        });
        match asking.get() {
            1 => ui.ask("Save?", "There are changes.", &["Cancel", "Discard", "Save"], move |a| {
                say(&format!("{a:?}"));
                asking.set(0);
            }),
            2 => ui.prompt("Name", "old.txt", ["Cancel", "Rename"], move |a| {
                say(&format!("{a:?}"));
                asking.set(0);
            }),
            _ => {}
        }
    });
}
fn log(w: &TestWindow) -> String {
    w.texts()[1].clone()
}

#[test]
fn menus_reach_the_system_and_come_back() {
    let mut w = TestWindow::new(400, 300, notes);
    assert_eq!(w.menus(), "File\n\t1\tSave\tCtrl+S\n\t-\n\t0\tPrint\tCtrl+P\n\t4\tQuit\nEdit\n\t5\tUndo\tCtrl+Z\n");
    w.choose("Save");
    assert_eq!((&*log(&w), w.title()), ("S 0", "notes1"));
    for nothing in [0, 2, 3, 99] {
        w.send(Event::Menu(nothing));
    }
    assert_eq!(log(&w), "S 0");
    w.type_text("a");
    assert_eq!(w.texts()[0], "atext");
    w.choose("Undo");
    assert_eq!(w.texts()[0], "text");
    assert!(!w.send(Event::Menu(4)), "the application should have ended");
}

#[test]
fn shortcuts_do_not_disturb_typing() {
    let mut w = TestWindow::new(400, 300, notes);
    w.keys("Ctrl+S");
    w.keys("F2");
    w.keys("Ctrl+P"); // cannot be chosen now
    w.type_text("x"); // has the keyboard, so this is text
    assert_eq!(w.texts()[..2], ["xtext", "S2 0"]);
    w.send(Event::Key { code: key::TAB, ch: None, mods: abi::gui::CTRL });
    w.type_text("x");
    assert_eq!(w.texts()[..2], ["xtext", "S2x 0"]);
    w.send(Event::SettingsChanged);
    assert_eq!(log(&w), "S2x 1");
}

#[test]
fn closing_can_wait_for_an_answer() {
    let mut w = TestWindow::new(400, 300, notes);
    assert!(w.send(Event::Close));
    w.keys("Ctrl+S"); // does not get past the dialog
    w.send(Event::Menu(1));
    w.type_text("\n"); // the main answer
    assert_eq!(log(&w), "Some(2) 0");
    w.type_text("!"); // the text has the keyboard again
    assert_eq!(w.texts()[0], "!text");
    w.send(Event::Close);
    w.advance(300);
    w.click("Discard");
    w.send(Event::Close);
    w.press(key::ESC);
    assert_eq!(log(&w), "Some(2)Some(1)None 0");
}

#[test]
fn a_prompt_begins_with_everything_selected() {
    let mut w = TestWindow::new(400, 300, notes);
    w.click("name");
    w.type_text("new");
    w.type_text("\n");
    assert_eq!(log(&w), "Some(\"new\") 0");
    w.click("name");
    w.advance(300);
    w.click("Cancel");
    assert_eq!(log(&w), "Some(\"new\")None 0");
}

#[test]
fn a_context_menu_is_about_what_is_under_it() {
    let mut w = TestWindow::new(400, 300, notes);
    w.keys("F2");
    w.right_click("text");
    assert!(w.texts().contains(&"All".into()));
    w.click("Copy"); // nothing is selected, so nothing happens
    assert_eq!(w.clipboard(), "");
    w.click("All");
    assert!(!w.texts().contains(&"All".into()));
    w.send(Event::RightDown { x: 12, y: 12 }); // on the selection, which stays
    w.press(key::DOWN);
    w.type_text("\n");
    assert_eq!(w.clipboard(), "text");
    // Beside the text, and too close to the edge for the menu
    w.send(Event::RightDown { x: 399, y: 30 });
    let (x, _, width, _) = w.find("All").unwrap();
    assert!(x + width < 400);
    w.press(key::ESC);
    w.type_text("u"); // nothing is selected any more
    assert_eq!(w.texts()[0], "textu");
}

fn adaptive(ui: &mut Ui) {
    let (w, h) = ui.window_size();
    ui.row(Modifier::new().fill(), |ui| {
        if w >= 400 {
            ui.text_with(Modifier::new().width(100), "side");
        }
        ui.column(Modifier::new().weight(1).fill_height(), |ui| {
            ui.text(format!("{w}x{h}"));
            ui.spacer();
            ui.text("bottom");
        });
    });
}

#[test]
fn the_layout_follows_the_window() {
    let mut w = TestWindow::new(300, 200, adaptive);
    assert_eq!(w.texts(), ["300x200", "bottom"]);
    w.resize(500, 400);
    assert_eq!(w.texts(), ["side", "500x400", "bottom"]);
    assert_eq!(w.find("bottom"), Some((100, 384, style::BODY.width("bottom"), 16)));
    assert_eq!(w.pixels().len(), 500 * 400);
    w.resize(120, 50);
    assert_eq!(w.find("bottom"), Some((0, 34, style::BODY.width("bottom"), 16)));
}

thread_local!(static COMPOSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn files(ui: &mut Ui) {
    let (chosen, opened) = (ui.remember(|| None::<usize>), ui.remember(|| None::<usize>));
    let count = ui.remember(|| 10_000);
    let open = move || opened.set(chosen.get());
    ui.column(Modifier::new().fill(), |ui| {
        ui.text(format!("{:?} {:?}", chosen.get(), opened.get()));
        let m = Modifier::new().fill_width().weight(1).autofocus().on_double_click(open);
        let m = m.on_key(move |code| match code {
            key::ENTER => open(),
            key::DELETE => count.set(5),
            _ => {}
        });
        let m = m.context_menu(move |m| m.item(format!("open {:?}", chosen.get()), "", open));
        ui.list(m, count.get(), 20, chosen.get(), move |i| chosen.set(i), |ui, i| {
            COMPOSED.set(COMPOSED.get() + 1);
            ui.text(format!("row {i}"));
        });
    });
}

#[test]
fn a_long_list_composes_what_is_in_view() {
    let mut w = TestWindow::new(200, 216, files); // ten rows
    COMPOSED.set(0);
    w.send(Event::Wheel { by: 1000, x: 9, y: 99 });
    assert!(COMPOSED.get() < 20, "{}", COMPOSED.get());
    assert_eq!(w.texts()[1..3], ["row 2400", "row 2401"]);
    w.send(Event::Wheel { by: 30_000, x: 9, y: 99 });
    assert_eq!(w.texts().last().unwrap(), "row 9999");
    w.resize(200, 416); // twenty rows: the end stays at the end
    assert_eq!((w.texts()[1].as_str(), w.texts().len()), ("row 9980", 21));
    w.press(key::DELETE);
    assert_eq!(w.texts()[1..], ["row 0", "row 1", "row 2", "row 3", "row 4"]);
}

#[test]
fn a_list_is_used_with_the_keyboard() {
    let mut w = TestWindow::new(200, 216, files);
    let on = |w: &TestWindow, what: &str| assert_eq!(w.texts()[0], what);
    w.press(key::DOWN);
    on(&w, "Some(0) None");
    w.press(key::UP);
    on(&w, "Some(0) None");
    (0..10).for_each(|_| w.press(key::DOWN));
    on(&w, "Some(10) None");
    assert_eq!(w.texts()[1..].first().unwrap(), "row 1"); // just far enough
    w.press(key::PAGE_DOWN);
    on(&w, "Some(19) None");
    w.press(key::END);
    w.press(key::DOWN);
    w.press(key::ENTER);
    on(&w, "Some(9999) Some(9999)");
    assert_eq!(w.texts().last().unwrap(), "row 9999");
    w.press(key::HOME);
    on(&w, "Some(0) Some(9999)");
    assert_eq!(w.texts()[1], "row 0");
}

#[test]
fn a_list_is_used_with_the_mouse() {
    let mut w = TestWindow::new(200, 216, files);
    w.send(Event::Wheel { by: 1, x: 9, y: 99 });
    w.click("row 7");
    assert_eq!(w.texts()[0], "Some(7) None");
    w.double_click("row 8");
    assert_eq!(w.texts()[0], "Some(8) Some(8)");
    w.right_click("row 4");
    w.click("open Some(4)");
    assert_eq!(w.texts()[0], "Some(4) Some(4)");
    w.press(key::DELETE); // five rows are left, and room below them
    w.send(Event::Down { x: 50, y: 200 });
    assert_eq!(w.texts()[0], "None Some(4)");
}

#[test]
fn what_can_be_clicked_lights_up() {
    let mut w = TestWindow::new(200, 216, files);
    let plain = w.pixels();
    w.send(Event::Hover { x: 100, y: 45 });
    let lit = w.pixels();
    let different: Vec<usize> = (0..plain.len()).filter(|&i| plain[i] != lit[i]).map(|i| i / 200).collect();
    assert_eq!((different.first(), different.last()), (Some(&36), Some(&55))); // row 1
    w.send(Event::Hover { x: -1, y: -1 });
    assert!(w.pixels() == plain);
}

fn picture(ui: &mut Ui) {
    const RED: u32 = 0xFFFF0000;
    let image = ui.remember(|| Image::new(4, 2, vec![RED, RED, 0xFF0000FF, 0xFF0000FF, RED, RED, 0, 0]));
    ui.image(Modifier::new().size(40, 40), &image.get());
    ui.image(Modifier::new(), &image.get());
    ui.image(Modifier::new().size(2, 1), &image.get());
}

#[test]
fn pictures_keep_their_proportions() {
    let w = TestWindow::new(40, 60, picture);
    let pixels = w.pixels();
    let at = |x: usize, y: usize| pixels[y * 40 + x];
    // 40 x 20, in the middle of 40 x 40
    assert_eq!((at(0, 9), at(0, 10), at(19, 29), at(0, 30)), (theme::PAPER, 0xFF0000, 0xFF0000, theme::PAPER));
    assert_eq!((at(20, 10), at(39, 19), at(39, 20)), (0xFF, 0xFF, theme::PAPER));
}
