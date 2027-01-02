//! Editing text: selection, clipboard, undo, and long texts.
use abi::gui::{shape, Event, SHIFT};
use canvas::key;
use seiva::prelude::*;
use seiva::TestWindow;

fn field(ui: &mut Ui) {
    let (value, other) = (ui.remember(String::new), ui.remember(String::new));
    ui.column(Modifier::new().padding(10).gap(10), |ui| {
        ui.text_field(Modifier::new().width(200), &value.get(), "first", move |t| value.set(t));
        ui.text_field(Modifier::new().width(200), &other.get(), "second", move |t| other.set(t));
        ui.button("upper", move || value.update(|v| *v = v.to_uppercase()));
        ui.button("clear", move || value.set(String::new()));
    });
}
/// A window with this typed into the first field
fn typed(text: &str) -> TestWindow {
    let mut w = TestWindow::new(300, 200, field);
    w.click("first");
    w.type_text(text);
    w
}
fn first(w: &TestWindow) -> String {
    w.texts().remove(0)
}

#[test]
fn the_keyboard_selects_and_replaces() {
    let mut w = typed("um dois três");
    w.keys("Shift+Left");
    w.keys("Shift+Left");
    w.type_text("X");
    assert_eq!(first(&w), "um dois trX");
    w.keys("Shift+Home");
    w.press(key::DELETE);
    assert_eq!(first(&w), "");
    w.type_text("abc");
    w.keys("Ctrl+A");
    w.press(key::LEFT); // to the beginning of the selection, which is gone then
    w.type_text("-");
    assert_eq!(first(&w), "-abc");
}

#[test]
fn words_are_passed_and_deleted_whole() {
    let mut w = typed("um dois, três");
    w.keys("Ctrl+Left");
    w.keys("Ctrl+Left");
    w.type_text("[");
    w.keys("Ctrl+Right");
    w.type_text("]");
    assert_eq!(first(&w), "um [dois], três");
    w.keys("Ctrl+Backspace");
    assert_eq!(first(&w), "um [, três");
    w.keys("Ctrl+Shift+Right");
    w.press(key::BACKSPACE);
    assert_eq!(first(&w), "um [");
    w.keys("Ctrl+Backspace");
    w.keys("Ctrl+Backspace");
    w.keys("Ctrl+Backspace");
    assert_eq!(first(&w), "");
}

#[test]
fn the_mouse_selects() {
    let mut w = typed("um dois três");
    w.double_click("um dois três"); // the middle of the field is after the text
    w.keys("Ctrl+C");
    assert_eq!(w.clipboard(), "três");
    // The text begins at 18.
    let after = |text| 18 + style::BODY.width(text) as i16;
    w.advance(1000);
    w.send(Event::Down { x: after("um "), y: 24 });
    w.send(Event::Drag { x: after("um dois") + 1, y: 24 });
    w.send(Event::Up { x: after("um dois") + 1, y: 24 });
    w.keys("Ctrl+X");
    assert_eq!((w.clipboard(), &*first(&w)), ("dois", "um  três"));
    w.send(Event::Hover { x: 30, y: 24 });
    assert_eq!(w.pointer(), shape::TEXT);
    w.send(Event::Hover { x: 290, y: 190 });
    assert_eq!(w.pointer(), shape::ARROW);
}

/// What a click hits is what has been drawn there, in every style.
#[test]
fn a_click_sets_the_cursor_where_it_is_drawn() {
    const TEXT: &str = "Água, WAVE\til (fi)";
    fn area(ui: &mut Ui, style: style::Style) {
        let d = ui.remember(|| Document::new(TEXT));
        ui.column(Modifier::new().fill(), |ui| {
            ui.text_area(Modifier::new().fill_width().weight(1).style(style), d, "");
            ui.text(d.with(|d| format!("{}", d.position().1)));
        });
    }
    let all: [(style::Style, fn(&mut Ui)); 3] =
        [(style::BODY, |ui| area(ui, style::BODY)), (style::TITLE, |ui| area(ui, style::TITLE)), (style::MONO, |ui| area(ui, style::MONO))];
    for (style, content) in all {
        let mut w = TestWindow::new(400, 200, content);
        for (n, (i, _)) in TEXT.char_indices().enumerate() {
            let x = 8 + style.width(&TEXT[..i]);
            w.send(Event::Down { x: x as i16, y: 12 });
            w.send(Event::Up { x: x as i16, y: 12 });
            assert_eq!(status(&w), format!("{}", n + 1), "{style:?}");
            // The line that shows the cursor is there, and not one beside it.
            let row = &w.pixels()[400 * 8..][..400];
            assert_eq!(row[x as usize - 1], theme::ACCENT, "{style:?} {n}");
            w.advance(1000); // not a double click
        }
    }
}

#[test]
fn text_moves_between_fields() {
    let mut w = typed("ação");
    w.keys("Ctrl+V"); // nothing has been copied
    w.keys("Ctrl+C"); // nothing is selected
    assert_eq!(w.clipboard(), "");
    w.keys("Ctrl+A");
    w.keys("Ctrl+C");
    w.click("second");
    w.keys("Ctrl+V");
    w.keys("Ctrl+V");
    assert_eq!(w.texts()[..2], ["ação", "açãoação"]);
}

#[test]
fn undo_goes_back_a_word_at_a_time() {
    let mut w = typed("um dois");
    w.press(key::BACKSPACE);
    w.press(key::BACKSPACE);
    let all = ["um do", "um dois", "um ", ""];
    for state in all {
        assert_eq!(first(&w), state);
        w.keys("Ctrl+Z");
    }
    for state in all.iter().rev() {
        assert_eq!(first(&w), *state);
        w.keys("Ctrl+Shift+Z");
    }
    // Something new ends what could be done again.
    w.keys("Ctrl+Z");
    w.type_text("!");
    w.keys("Ctrl+Y");
    assert_eq!(first(&w), "um dois!");
    // Moving the cursor separates.
    w.press(key::HOME);
    w.type_text("a");
    w.press(key::END);
    w.type_text("b");
    w.keys("Ctrl+Z");
    assert_eq!(first(&w), "aum dois!");
}

#[test]
fn the_application_can_change_the_value() {
    let mut w = typed("abc");
    w.click("upper");
    assert_eq!(first(&w), "ABC");
    w.click("ABC");
    w.press(key::HOME);
    w.press(key::RIGHT);
    w.type_text("x");
    assert_eq!(first(&w), "AxBC");
    w.click("clear");
    assert_eq!(first(&w), "");
    w.click("first");
    w.type_text("y");
    assert_eq!(first(&w), "y");
}

fn refusing(ui: &mut Ui) {
    let digits = ui.remember(String::new);
    let only_digits = move |t: String| {
        if t.chars().all(|c| c.is_ascii_digit()) {
            digits.set(t)
        }
    };
    ui.text_field(Modifier::new().width(100).autofocus(), &digits.get(), "", only_digits);
}

#[test]
fn a_refused_change_leaves_no_trace() {
    let mut w = TestWindow::new(200, 100, refusing);
    w.type_text("12");
    w.press(key::LEFT);
    w.type_text("x");
    assert_eq!(first(&w), "12");
    w.type_text("3");
    assert_eq!(first(&w), "132");
}

fn editor(ui: &mut Ui) {
    let d = ui.remember(|| Document::new("um\ndois três\n\nquatro"));
    let query = ui.remember(String::new);
    let next = move || {
        d.update(|d| {
            if let Some(found) = d.find(&query.get(), d.selection().end) {
                d.select(found);
            }
        })
    };
    ui.column(Modifier::new().fill(), |ui| {
        ui.text_area(Modifier::new().fill_width().weight(1).autofocus(), d, "");
        ui.text_field_submit(Modifier::new().fill_width(), &query.get(), "find", move |t| query.set(t), next);
        ui.text(d.with(|d| format!("{:?} {:?}", d.position(), &d.text()[d.selection()])));
    });
}
fn status(w: &TestWindow) -> String {
    w.texts().pop().unwrap()
}

#[test]
fn a_text_area_has_lines() {
    let mut w = TestWindow::new(300, 200, editor);
    w.press(key::DOWN);
    w.press(key::END);
    assert_eq!(status(&w), "(2, 10) \"\"");
    // The column survives a shorter line.
    w.press(key::DOWN);
    w.press(key::DOWN);
    assert_eq!(status(&w), "(4, 7) \"\"");
    w.press(key::UP);
    w.press(key::UP);
    assert_eq!(status(&w), "(2, 10) \"\"");
    w.type_text("\n\tx");
    assert_eq!(first(&w), "um\ndois três\n    x\n\nquatro");
    w.press(key::BACKSPACE);
    w.type_text("  \t|");
    assert_eq!(first(&w), "um\ndois três\n        |\n\nquatro");
    w.keys("Ctrl+Home");
    w.send(Event::Key { code: key::DOWN, ch: None, mods: SHIFT });
    assert_eq!(status(&w), "(2, 1) \"um\\n\"");
    w.press(key::DELETE);
    assert!(first(&w).starts_with("dois"));
    w.press(key::UP); // above the first line is its beginning
    assert_eq!(status(&w), "(1, 1) \"\"");
    w.keys("Shift+PageDown");
    w.keys("Ctrl+C");
    assert_eq!(w.clipboard(), first(&w));
    // Shift and Tab leaves the text; Tab alone is a part of it.
    w.send(Event::Key { code: key::TAB, ch: Some('\t'), mods: SHIFT });
    w.type_text("z");
    assert_eq!(w.texts()[1], "z");
}

#[test]
fn finding_goes_around_and_ignores_capitals() {
    let mut w = TestWindow::new(300, 200, editor);
    w.click("find");
    w.type_text("TR\n");
    assert_eq!(status(&w), "(2, 8) \"tr\"");
    w.keys("Ctrl+A");
    w.type_text("u\n");
    assert_eq!(status(&w), "(4, 3) \"u\"");
    w.type_text("\n");
    assert_eq!(status(&w), "(1, 2) \"u\"");
    w.type_text("?\n"); // no such thing
    assert_eq!(status(&w), "(1, 2) \"u\"");
    let d = Document::new("aaçãob");
    assert_eq!(d.find("açã", 0), Some(1..6));
    assert_eq!(d.find("açã", 2), Some(1..6));
    assert_eq!((d.find("", 0), d.find("bb", 0), d.find("B", 99)), (None, None, Some(7..8)));
}

fn large(ui: &mut Ui) {
    let d = ui.remember(|| Document::new("uma linha de um texto comprido\n".repeat(34_000)));
    ui.column(Modifier::new().fill(), |ui| {
        ui.text_area(Modifier::new().fill_width().weight(1).autofocus(), d, "");
        ui.text(d.with(|d| format!("{}", d.position().0)));
    });
}

#[test]
fn a_megabyte_is_edited_without_delay() {
    let mut w = TestWindow::new(600, 400, large);
    let started = std::time::Instant::now();
    w.keys("Ctrl+End");
    assert_eq!(w.texts()[1], "34001");
    // The end of the text is in view: typing there shows.
    let before = w.pixels();
    w.type_text("x");
    assert!(w.pixels() != before);
    w.press(key::PAGE_UP);
    assert_eq!(w.texts()[1], "33982");
    w.keys("Ctrl+Home");
    for _ in 0..200 {
        w.type_text("a\n");
        w.pixels();
    }
    w.send(Event::Wheel { by: 100, x: 9, y: 9 });
    assert_eq!(w.texts()[1], "201"); // scrolling does not move the cursor
    // Generous, for builds without optimization on a busy machine
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}
