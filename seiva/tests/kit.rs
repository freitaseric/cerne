//! Components, animation and the state kept over a hot reload.
use canvas::key;
use seiva::prelude::*;
use seiva::TestWindow;

fn kit(ui: &mut Ui) {
    let on = ui.saved("on", || false);
    let level = ui.saved("level", || 0u32);
    let open = ui.saved("open", || false);
    ui.stack(Modifier::new().fill(), |ui| {
        ui.column(Modifier::new().fill_width(), |ui| {
            ui.switch(on.get(), move |v| on.set(v));
            ui.slider(level.get(), 100, move |v| level.set(v));
            ui.text(format!("{} {}", on.get(), level.get()));
            ui.button("ask", move || open.set(true));
        });
        if open.get() {
            ui.dialog("sure?", move || open.set(false), |ui| ui.button("yes", move || open.set(false)));
        }
    });
}

fn click_at(w: &mut TestWindow, x: i16, y: i16) {
    w.send(abi::gui::Event::Down { x, y });
    w.send(abi::gui::Event::Up { x, y });
}

#[test]
fn switch_and_slider() {
    let mut w = TestWindow::new(400, 300, kit);
    click_at(&mut w, 10, 10);
    click_at(&mut w, 399, 36); // the right end of the slider
    assert_eq!(w.texts()[0], "true 100");
    w.press(key::LEFT);
    assert_eq!(w.texts()[0], "true 99");
    w.send(abi::gui::Event::Down { x: 200, y: 36 });
    w.send(abi::gui::Event::Drag { x: -50, y: 200 });
    assert_eq!(w.texts()[0], "true 0");
}

#[test]
fn a_dialog_keeps_input_from_what_is_behind() {
    let mut w = TestWindow::new(400, 300, kit);
    w.click("ask");
    click_at(&mut w, 10, 10); // on the switch, which is behind: dismisses
    assert_eq!(w.texts(), ["false 0", "ask"]);
    w.click("ask");
    w.advance(300);
    w.click("sure?"); // inside the dialog
    assert!(w.texts().contains(&"sure?".into()));
    w.press(key::TAB);
    w.type_text("\n"); // "yes" is all that the keyboard reaches
    assert_eq!(w.texts(), ["false 0", "ask"]);
    w.click("ask");
    w.press(key::ESC);
    assert_eq!(w.texts(), ["false 0", "ask"]);
}

#[test]
fn saved_state_survives_a_reload() {
    let mut w = TestWindow::new(400, 300, kit);
    click_at(&mut w, 10, 10);
    let snapshot = w.snapshot();
    assert_eq!(TestWindow::reloaded(400, 300, kit, &snapshot).texts()[0], "true 0");
    // Damaged or cut off bytes must not panic.
    for n in 0..snapshot.len() {
        TestWindow::reloaded(400, 300, kit, &snapshot[..n]);
    }
}

fn moving(ui: &mut Ui) {
    let go = ui.remember(|| false);
    let x = ui.animate_with(if go.get() { 100 } else { 0 }, 200, easing::LINEAR);
    ui.column(Modifier::new(), |ui| {
        ui.button("go", move || go.set(true));
        ui.text(format!("{x}"));
    });
}

#[test]
fn animations_move_and_then_stop() {
    let mut w = TestWindow::new(200, 100, moving);
    w.click("go");
    w.advance(96);
    let half: i32 = w.texts()[1].parse().unwrap();
    assert!((30..70).contains(&half), "{half}");
    w.advance(200);
    assert_eq!(w.texts()[1], "100");
}

#[test]
fn dense_screens_use_the_same_coordinates() {
    let mut pixels = vec![0u32; 40 * 40];
    let mut c = Canvas::scaled(&mut pixels, 20, 20, 2);
    c.fill(rect(1, 1, 2, 2), 0xFFFFFF);
    c.round(rect(10, 10, 10, 10), 5, 0xFFFFFF, 255, None);
    c.smooth_text(12, 0, "Wg", 0xFFFFFF, 1); // cut off at the edges, not a panic
    assert_eq!((pixels[2 * 40 + 2], pixels[5 * 40 + 5], pixels[6 * 40 + 6]), (0xFFFFFF, 0xFFFFFF, 0));
    assert_eq!(pixels[30 * 40 + 30], 0xFFFFFF);
}
