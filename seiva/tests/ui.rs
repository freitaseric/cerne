//! Runs on the developer's computer: ./run.sh test, or
//! cargo test -p seiva --target <your computer's target>
use canvas::key;
use seiva::prelude::*;
use seiva::TestWindow;

fn counter(ui: &mut Ui) {
    let n = ui.remember(|| 0);
    ui.column(Modifier::new().padding(10).gap(5), |ui| {
        ui.text(format!("n = {}", n.get()));
        ui.button("more", move || n.update(|n| *n += 1));
        if n.get() >= 2 {
            let extra = ui.remember(|| 100);
            ui.text(format!("extra = {}", extra.get()));
            ui.outlined_button("extra more", move || extra.update(|e| *e += 1));
        }
        ui.outlined_button("reset", move || n.set(0));
    });
}

#[test]
fn state_lives_as_long_as_its_element() {
    let mut w = TestWindow::new(300, 300, counter);
    assert_eq!(w.texts(), ["n = 0", "more", "reset"]);
    let before = w.remembered();
    w.click("more");
    w.click("more");
    w.click("extra more");
    assert_eq!(w.texts(), ["n = 2", "more", "extra = 101", "extra more", "reset"]);
    w.click("reset");
    assert_eq!((w.texts().len(), w.remembered()), (3, before));
    w.click("more");
    w.click("more");
    assert!(w.texts().contains(&"extra = 100".into()), "state came back from the dead");
}

#[test]
fn a_click_needs_press_and_release_on_the_same_button() {
    use abi::gui::Event;
    let mut w = TestWindow::new(300, 300, counter);
    let (x, y, ..) = w.find("more").unwrap();
    w.send(Event::Down { x: x as i16, y: y as i16 });
    w.send(Event::Up { x: 250, y: 250 });
    assert_eq!(w.texts()[0], "n = 0");
}

#[test]
fn the_keyboard_reaches_everything() {
    let mut w = TestWindow::new(300, 300, counter);
    w.press(key::TAB);
    w.type_text("  \n");
    assert_eq!(w.texts()[0], "n = 3");
    for _ in 0..2 {
        w.press(key::TAB);
    }
    w.type_text("\n"); // "reset"
    assert_eq!(w.texts()[0], "n = 0");
}

fn list(ui: &mut Ui) {
    let items = ui.remember(|| vec!['a', 'b', 'c']);
    ui.button("drop first", move || {
        items.update(|i| i.remove(0));
    });
    ui.column(Modifier::new().padding(40), |ui| {
        for item in items.get() {
            ui.key(item, |ui| {
                let clicks = ui.remember(|| 0);
                let label = format!("{item}{}", clicks.get());
                ui.outlined_button(label, move || clicks.update(|c| *c += 1));
            });
        }
    });
}

#[test]
fn keys_keep_state_with_its_item() {
    let mut w = TestWindow::new(300, 300, list);
    w.click("b0");
    w.click("b1");
    w.click("drop first");
    assert_eq!(w.texts(), ["drop first", "b2", "c0"]);
}

fn form(ui: &mut Ui) {
    let name = ui.remember(String::new);
    let sent = ui.remember(|| None::<String>);
    ui.column(Modifier::new(), |ui| {
        ui.text_field_submit(
            Modifier::new().fill_width(), &name.get(), "name",
            // At most 8 characters: the application has the last word.
            move |t| if t.chars().count() <= 8 { name.set(t) },
            move || {
                sent.set(Some(name.get()));
                name.set(String::new());
            },
        );
        ui.text(format!("{:?}", sent.get()));
    });
}

#[test]
fn text_fields() {
    let mut w = TestWindow::new(300, 100, form);
    w.type_text("lost"); // nothing has the keyboard yet
    w.click("name");
    w.type_text("açãoX");
    w.press(key::BACKSPACE);
    w.press(key::HOME);
    w.press(key::RIGHT);
    w.type_text("-");
    w.press(key::DELETE);
    assert_eq!(w.texts()[0], "a-ão");
    w.press(key::END);
    w.type_text("1234567");
    assert_eq!(w.texts()[0], "a-ão1234");
    w.type_text("\n");
    assert_eq!(w.texts(), ["", "Some(\"a-ão1234\")"]);
    w.type_text("ok");
    assert_eq!(w.texts()[0], "ok");
}

fn clock(ui: &mut Ui) {
    let (ticks, loads) = (ui.remember(|| 0), ui.remember(|| 0));
    ui.launched_effect(ticks.get() / 3, move || loads.update(|l| *l += 1));
    if ticks.get() < 7 {
        ui.every(100, move || ticks.update(|t| *t += 1));
    }
    ui.text(format!("{} {}", ticks.get(), loads.get()));
}

#[test]
fn timers_and_effects() {
    let mut w = TestWindow::new(100, 100, clock);
    assert_eq!(w.texts(), ["0 1"]);
    w.advance(250);
    assert_eq!(w.texts(), ["2 1"]);
    w.advance(1000);
    assert_eq!(w.texts(), ["7 3"]); // stopped by itself
}

fn arrangement(ui: &mut Ui) {
    ui.column(Modifier::new().fill().padding(10).gap(4), |ui| {
        ui.row(Modifier::new().fill_width(), |ui| {
            ui.text("L");
            ui.spacer();
            ui.text("R");
        });
        ui.row(Modifier::new().fill_width().weight(1).align(Align::Center), |ui| {
            ui.text_with(Modifier::new().weight(1), "one");
            ui.text_with(Modifier::new().weight(3), "three");
        });
        ui.text_with(Modifier::new().width(50), "a long text breaks");
    });
}

#[test]
fn layout() {
    let w = TestWindow::new(220, 200, arrangement);
    let wide = |text| style::BODY.width(text);
    assert_eq!(w.find("L"), Some((10, 10, wide("L"), 16)));
    assert_eq!(w.find("R"), Some((210 - wide("R"), 10, wide("R"), 16)));
    assert_eq!(w.find("a long text breaks"), Some((10, 142, 50, 48)));
    // 220 x 200, less padding, gaps, the first row and the last text
    assert_eq!(w.find("one"), Some((10, 76, 50, 16)));
    assert_eq!(w.find("three"), Some((60, 76, 150, 16)));
}

fn styles(ui: &mut Ui) {
    ui.title("title");
    ui.heading("heading");
    ui.caption("caption");
    ui.text_with(Modifier::new().mono(), "mono");
    ui.text_with(Modifier::new().width(60).one_line(), "too long for one line");
    ui.icon(Modifier::new(), "files");
    ui.symbol(Modifier::new().size(20, 20), Symbol::Search);
}

#[test]
fn text_has_styles() {
    let w = TestWindow::new(300, 300, |ui| ui.column(Modifier::new(), styles));
    let size = |text| w.find(text).map(|(_, _, w, h)| (w, h)).unwrap();
    for (text, s) in [("title", style::TITLE), ("heading", style::HEADING), ("caption", style::CAPTION), ("mono", style::MONO)] {
        assert_eq!(size(text), (s.width(text), s.line));
    }
    assert_eq!(size("mono"), (4 * 8, 16));
    assert_eq!(size("too long for one line"), (60, 16));
    // The icon is below all of this.
    let y = w.find("too long for one line").unwrap().1 + 16;
    assert!(w.pixels()[((y + 16) * 300) as usize..][..32].iter().any(|&p| p != theme::PAPER));
}

fn long(ui: &mut Ui) {
    ui.scroll_column(Modifier::new().fill(), |ui| {
        (0..100).for_each(|i| ui.text(format!("{i}")));
    });
}

#[test]
fn scrolling() {
    use abi::gui::Event;
    let mut w = TestWindow::new(100, 160, long);
    assert_eq!(w.texts().len(), 10);
    w.send(Event::Wheel { by: 1, x: 5, y: 5 });
    assert_eq!(w.texts()[0], "3");
    w.send(Event::Wheel { by: 1000, x: 5, y: 5 });
    assert_eq!(w.texts().last().unwrap(), "99");
    w.send(Event::Wheel { by: -1000, x: 5, y: 5 });
    assert_eq!(w.texts()[0], "0");
}

#[test]
fn nothing_is_drawn_outside_tiny_windows() {
    for (w, h) in [(1, 1), (5, 300), (300, 5)] {
        for content in [counter as fn(&mut Ui), list, form, arrangement, long] {
            TestWindow::new(w, h, content).pixels();
        }
    }
}
