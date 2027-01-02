//! Components in the style of Material Design 3. As with the other elements,
//! the caller owns the values.
use crate::layout::{Field, Kind};
use crate::{easing, mix, rect, Align, Arrange, Document, Modifier, Ui};
use alloc::{rc::Rc, string::String, vec::Vec};
use canvas::{key, text_width, CAPTION, CH, HEADING, TITLE};
use core::panic::Location;

impl Ui<'_> {
    // --- Actions

    /// A button between the main one and the outlined one
    #[track_caller]
    pub fn tonal_button(&mut self, label: impl Into<String>, on_click: impl Fn() + 'static) {
        let t = self.theme;
        let m = Modifier::new().background(t.secondary_container).on_click(on_click);
        self.label_box(m, t.on_secondary_container, label.into());
    }
    /// The least prominent action
    #[track_caller]
    pub fn text_button(&mut self, label: impl Into<String>, on_click: impl Fn() + 'static) {
        let t = self.theme;
        self.label_box(Modifier::new().background(t.surface).on_click(on_click), t.primary, label.into());
    }
    /// A floating action button. Put it in a `stack` to float it.
    #[track_caller]
    pub fn fab(&mut self, icon: impl Into<String>, on_click: impl Fn() + 'static) {
        let t = self.theme;
        let key = self.place(Location::caller());
        let children = self.inside(key, |ui| ui.text_with(Modifier::new().style(TITLE).color(t.on_primary), icon));
        let m = Modifier::new().size(56, 56).background(t.primary).radius(t.radius).elevation(4);
        self.add(key, m.align(Align::Center).arrange(Arrange::Center).on_click(on_click), Kind::Stack, children);
    }
    /// A small option that is on or off, such as a filter
    #[track_caller]
    pub fn chip(&mut self, label: impl Into<String>, selected: bool, on_click: impl Fn() + 'static) {
        let t = self.theme;
        let mut m = Modifier::new().on_click(on_click);
        m = if selected { m.background(t.secondary_container) } else { m.background(t.surface).border(t.outline) };
        self.label_box(m, if selected { t.on_secondary_container } else { t.on_surface_variant }, label.into());
    }

    // --- Values

    /// On or off, with a thumb that slides
    #[track_caller]
    pub fn switch(&mut self, checked: bool, on_change: impl Fn(bool) + 'static) {
        let t = self.theme;
        let key = self.place(Location::caller());
        let children = self.inside(key, |ui| {
            let on = ui.animate_with(if checked { 1000 } else { 0 }, 150, easing::EASE_OUT);
            ui.canvas(Modifier::new().size(44, 24), move |c, r| {
                let part = (on.clamp(0, 1000) * 255 / 1000) as u32;
                c.round(r, r.h / 2, mix(t.surface_container, t.primary, part), 255, None);
                if part < 255 {
                    c.round(r, r.h / 2, t.outline, 255 - part, Some(2));
                }
                let size = 12 + on * 6 / 1000;
                let x = r.x + 12 + on * (r.w - 24) / 1000 - size / 2;
                let thumb = rect(x, r.y + (r.h - size) / 2, size, size);
                c.round(thumb, size / 2, mix(t.outline, t.on_primary, part), 255, None);
            });
        });
        let m = Modifier::new().radius(12).on_click(move || on_change(!checked));
        self.add(key, m, Kind::Stack, children);
    }
    /// One of several; `selected` is whether it is this one.
    #[track_caller]
    pub fn radio(&mut self, label: impl Into<String>, selected: bool, on_select: impl Fn() + 'static) {
        let t = self.theme;
        let key = self.place(Location::caller());
        let children = self.inside(key, |ui| {
            ui.canvas(Modifier::new().size(18, 18), move |c, r| {
                let color = if selected { t.primary } else { t.on_surface_variant };
                c.round(r, r.w / 2, color, 255, Some(2));
                if selected {
                    c.round(rect(r.x + 4, r.y + 4, r.w - 8, r.h - 8), r.w, color, 255, None);
                }
            });
            ui.text(label);
        });
        let m = Modifier::new().gap(8).padding_xy(4, 4).align(Align::Center).radius(8).on_click(on_select);
        self.add(key, m, Kind::Row, children);
    }
    /// A value from 0 to `max`, set with the mouse or the arrow keys
    #[track_caller]
    pub fn slider(&mut self, value: u32, max: u32, on_change: impl Fn(u32) + 'static) {
        let t = self.theme;
        let key = self.place(Location::caller());
        let (value, max) = (value.min(max), max.max(1));
        let change = Rc::new(on_change);
        let by_key = change.clone();
        let m = Modifier::new()
            .fill_width()
            .height(24)
            .radius(12)
            .on_pointer(move |x, _, w, _| {
                let track = (w - 20).max(1) as i64;
                let x = (x as i64 - 10).clamp(0, track);
                change(((x * max as i64 + track / 2) / track) as u32);
            })
            .on_key(move |code| match code {
                key::LEFT => by_key(value.saturating_sub(1)),
                key::RIGHT => by_key(value.saturating_add(1).min(max)),
                _ => {}
            });
        let paint = move |c: &mut crate::Canvas, r: crate::Rect| {
            let x = r.x + 10 + ((r.w - 20).max(0) as i64 * value as i64 / max as i64) as i32;
            let y = r.y + r.h / 2;
            c.round(rect(r.x + 10, y - 2, r.w - 20, 4), 2, t.secondary_container, 255, None);
            c.round(rect(r.x + 10, y - 2, x - r.x - 10, 4), 2, t.primary, 255, None);
            c.round(rect(x - 9, y - 9, 18, 18), 9, t.primary, 255, None);
        };
        self.add(key, m, Kind::Canvas(Rc::new(paint)), Vec::new());
    }
    /// Something takes time, and nobody knows how much.
    #[track_caller]
    pub fn spinner(&mut self) {
        let t = self.theme;
        let now = self.frame_ms();
        self.canvas(Modifier::new().size(32, 32), move |c, r| {
            // Eight points of a circle, fading behind the one that leads
            const AT: [(i32, i32); 8] = [(0, -12), (8, -8), (12, 0), (8, 8), (0, 12), (-8, 8), (-12, 0), (-8, -8)];
            let first = (now / 90 % 8) as usize;
            for (i, (x, y)) in AT.iter().enumerate() {
                let age = (first + 8 - i) % 8;
                let dot = rect(r.x + r.w / 2 + x - 3, r.y + r.h / 2 + y - 3, 6, 6);
                c.round(dot, 3, t.primary, 255 - age as u32 * 30, None);
            }
        });
    }

    // --- Layout and navigation

    /// A raised area that groups related things
    #[track_caller]
    pub fn card(&mut self, modifier: Modifier, content: impl FnOnce(&mut Ui)) {
        let t = self.theme;
        let mut m = modifier;
        if m.padding == [0; 4] {
            m = m.padding(16);
        }
        m.background.get_or_insert(t.surface_container);
        if m.radius == 0 {
            m.radius = t.radius * 3 / 5;
        }
        if m.elevation == 0 {
            m = m.elevation(2);
        }
        let key = self.place(Location::caller());
        let children = self.inside(key, content);
        self.add(key, m, Kind::Column, children);
    }
    /// Cells from left to right and then down, all as wide as each other
    #[track_caller]
    pub fn grid(&mut self, columns: usize, count: usize, gap: i32, mut cell: impl FnMut(&mut Ui, usize)) {
        let columns = columns.max(1);
        self.column(Modifier::new().fill_width().gap(gap), |ui| {
            for first in (0..count).step_by(columns) {
                ui.row(Modifier::new().fill_width().gap(gap), |ui| {
                    for i in first..first + columns {
                        ui.column(Modifier::new().weight(1), |ui| {
                            if i < count {
                                cell(ui, i);
                            }
                        });
                    }
                });
            }
        });
    }
    /// The bar at the top, with the name of the page and its actions
    #[track_caller]
    pub fn top_bar(&mut self, title: impl Into<String>, actions: impl FnOnce(&mut Ui)) {
        let m = Modifier::new().fill_width().padding_xy(16, 12).gap(8).align(Align::Center);
        self.row(m.background(self.theme.surface_container), |ui| {
            ui.text_with(Modifier::new().style(TITLE).one_line().weight(1), title);
            actions(ui);
        });
    }
    /// Pages to choose from, with a line under the one shown
    #[track_caller]
    pub fn tabs(&mut self, names: &[&str], selected: usize, on_select: impl Fn(usize) + 'static) {
        let t = self.theme;
        let on_select = Rc::new(on_select);
        self.row(Modifier::new().fill_width(), |ui| {
            for (i, name) in names.iter().enumerate() {
                let (on_select, chosen) = (on_select.clone(), i == selected);
                let m = Modifier::new().weight(1).gap(6).align(Align::Center).on_click(move || on_select(i));
                ui.column(m, |ui| {
                    let ink = if chosen { t.primary } else { t.on_surface_variant };
                    ui.text_with(Modifier::new().color(ink).one_line(), *name);
                    let line = if chosen { t.primary } else { t.outline_variant };
                    ui.stack(Modifier::new().fill_width().height(3).background(line), |_| {});
                });
            }
        });
    }
    /// The main destinations, at the bottom: (icon, name) of each
    #[track_caller]
    pub fn nav_bar(&mut self, items: &[(&str, &str)], selected: usize, on_select: impl Fn(usize) + 'static) {
        let t = self.theme;
        let on_select = Rc::new(on_select);
        let m = Modifier::new().fill_width().padding_xy(0, 8).background(t.surface_container);
        self.row(m, |ui| {
            for (i, (icon, name)) in items.iter().enumerate() {
                let (on_select, chosen) = (on_select.clone(), i == selected);
                let m = Modifier::new().weight(1).align(Align::Center).gap(2).on_click(move || on_select(i));
                ui.column(m, |ui| {
                    let mut pill = Modifier::new().size(56, CH + 8).radius(t.radius).align(Align::Center);
                    if chosen {
                        pill = pill.background(t.secondary_container);
                    }
                    ui.stack(pill.arrange(Arrange::Center), |ui| ui.text(*icon));
                    ui.text_with(Modifier::new().style(CAPTION).one_line(), *name);
                });
            }
        });
    }
    /// A line of a list: a title, a smaller second line, and something at the end
    #[track_caller]
    pub fn list_item(&mut self, title: impl Into<String>, detail: &str, end: impl FnOnce(&mut Ui)) {
        self.row(Modifier::new().fill_width().padding_xy(16, 8).gap(12).align(Align::Center), |ui| {
            ui.column(Modifier::new().weight(1), |ui| {
                ui.text(title);
                if !detail.is_empty() {
                    ui.caption(detail);
                }
            });
            end(ui);
        });
    }

    // --- Over everything else: call these last, in a `stack` that fills the window

    /// A question that has to be answered first. Escape, or a click beside it,
    /// calls `on_dismiss`.
    #[track_caller]
    pub fn dialog(&mut self, title: impl Into<String>, on_dismiss: impl Fn() + 'static, content: impl FnOnce(&mut Ui)) {
        let key = self.place(Location::caller());
        self.dialog_of(key, 280, title.into(), on_dismiss, content);
    }
    fn dialog_of(
        &mut self, key: u64, width: i32, title: String, on_dismiss: impl Fn() + 'static, content: impl FnOnce(&mut Ui),
    ) {
        let t = self.theme;
        let children = self.inside(key, |ui| {
            let rise = ui.animate_entry(24, 200);
            let m = Modifier::new().width(width).padding(24).gap(16).offset(0, rise).elevation(8);
            // Clicks on the dialog itself must not reach what dismisses it.
            let m = m.background(t.surface_container).radius(t.radius).on_pointer(|_, _, _, _| {});
            ui.column(m, |ui| {
                ui.text_with(Modifier::new().style(HEADING), title);
                content(ui);
            });
        });
        let mut m = Modifier::new().fill().align(Align::Center).arrange(Arrange::Center).on_click(on_dismiss);
        m.modal = true;
        let scrim = |c: &mut crate::Canvas, r: crate::Rect| c.round(r, 0, 0, 110, None);
        // The scrim first, so that the dialog is drawn over it
        let mut all = alloc::vec![crate::layout::Node::new(
            key ^ 1, Modifier::new().fill(), Kind::Canvas(Rc::new(scrim)), Vec::new(),
        )];
        all.extend(children);
        self.add(key, m, Kind::Stack, all);
    }
    /// A dialog with a text and a button for each answer. The last answer is the
    /// main one, which Enter chooses. `on_answer` gets the number of the answer,
    /// or None if the dialog was dismissed. With one answer, it is a message.
    #[track_caller]
    pub fn ask(
        &mut self, title: impl Into<String>, text: impl Into<String>, answers: &[&str],
        on_answer: impl Fn(Option<usize>) + 'static,
    ) {
        let key = self.place(Location::caller());
        let on_answer = Rc::new(on_answer);
        let dismiss = on_answer.clone();
        self.dialog_of(key, width_for(answers), title.into(), move || dismiss(None), |ui| {
            ui.text(text);
            ui.answers(answers, true, move |i| on_answer(Some(i)));
        });
    }
    /// A dialog that asks for a line of text, such as a name. It begins as
    /// `value`, all selected. `answers` are the button that cancels and the main
    /// one; `on_answer` gets the text, or None.
    #[track_caller]
    pub fn prompt(
        &mut self, title: impl Into<String>, value: &str, answers: [&str; 2],
        on_answer: impl Fn(Option<String>) + 'static,
    ) {
        let key = self.place(Location::caller());
        let on_answer = Rc::new(on_answer);
        let dismiss = on_answer.clone();
        self.dialog_of(key, width_for(&answers), title.into(), move || dismiss(None), |ui| {
            let document = ui.remember(|| {
                let mut d = Document::new(value);
                d.select(0..value.len());
                d
            });
            let (submit, button) = (on_answer.clone(), on_answer);
            let done = move || document.with(|d| d.text().into());
            let on_submit = Some(Rc::new(move || submit(Some(done()))) as crate::state::Handler);
            let field = Field { document, hint: String::new(), many_lines: false, on_change: None, on_submit };
            let key = ui.place(Location::caller());
            ui.add_field(key, Modifier::new().fill_width().autofocus(), field);
            ui.answers(&answers, false, move |i| button((i == 1).then(done)));
        });
    }
    /// The buttons of a dialog
    fn answers(&mut self, answers: &[&str], focus: bool, on_answer: impl Fn(usize) + 'static) {
        let (t, on_answer) = (self.theme, Rc::new(on_answer));
        self.row(Modifier::new().fill_width().gap(8).arrange(Arrange::End), |ui| {
            for (i, answer) in answers.iter().enumerate() {
                let f = on_answer.clone();
                if i + 1 < answers.len() {
                    // A text button in the color of the dialog
                    let m = Modifier::new().background(t.surface_container).on_click(move || f(i));
                    ui.label_box(m, t.primary, (*answer).into());
                    continue;
                }
                let mut m = Modifier::new().background(t.primary).on_click(move || f(i));
                m.autofocus = focus;
                ui.label_box(m, t.on_primary, (*answer).into());
            }
        });
    }
    /// A short message at the bottom. The application decides when it goes away.
    #[track_caller]
    pub fn snackbar(&mut self, message: impl Into<String>) {
        let t = self.theme;
        self.column(Modifier::new().fill().padding(12).arrange(Arrange::End), |ui| {
            let rise = ui.animate_entry(32, 200);
            let m = Modifier::new().fill_width().padding_xy(16, 12).offset(0, rise).radius(4).elevation(4);
            ui.row(m.background(t.inverse_surface), |ui| {
                ui.text_with(Modifier::new().color(t.inverse_on_surface), message);
            });
        });
    }
    /// From `distance` to 0, once, when this appears
    #[track_caller]
    fn animate_entry(&mut self, distance: i32, ms: u64) -> i32 {
        let shown = self.remember(|| false);
        let target = if shown.get() { 0 } else { distance };
        let value = self.animate_with(target, ms, easing::EASE_OUT);
        if !shown.get() {
            shown.update_silently(|s| *s = true);
            self.frame_ms();
        }
        value
    }
}

/// Of a dialog, for these buttons to fit next to each other
fn width_for(answers: &[&str]) -> i32 {
    (answers.iter().map(|a| text_width(a) + 28 + 8).sum::<i32>() + 40).max(320)
}
