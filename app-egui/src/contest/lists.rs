//! A list the admin can add to without limit in sight. On the page: the add row on top, so it is
//! never pushed off screen, the first rows, and a line with the count and "View all\u{2026}". The
//! button opens a window with a search and every row, laid out only as far as they are in view, so a
//! thousand of them stay fast.

use eframe::egui::{self, Align, Layout, ScrollArea, Ui};

use crate::i18n::{tr, trn};
use crate::kit;
use crate::theme::{Weight, tokens};
use crate::widgets::{self, Btn, Input};

/// The height of one row of the list, line included (`ListRow` is 42 high, the line 1).
pub const ROW: f32 = 43.0;
/// The height of the list in its window.
const WINDOW_LIST: f32 = 400.0;

/// What the admin typed beside a list, and whether its window is open.
#[derive(Default)]
pub struct ListInput {
    pub add: String,
    pub search: String,
    /// Why the last add was refused; gone as soon as the text changes.
    pub note: String,
    pub open: bool,
}

pub struct Spec<'a> {
    /// Stable id for the "View all" dialog and its scroll area.
    pub id: &'a str,
    /// The title of the window, and what the list is called.
    pub title: &'a str,
    /// The key of the counted line under the list, "{total} of {n} sites", counted by `cap`.
    pub noun: &'a str,
    /// The most rows the list takes; the add button waits at this many.
    pub cap: usize,
    pub add_hint: &'a str,
    pub add_label: &'a str,
    /// What a screen reader calls the box next to the button.
    pub add_name: &'a str,
    pub search_hint: &'a str,
    /// Said under the add row when the list is full.
    pub full: &'a str,
    /// Rows shown on the page; the window shows all.
    pub first: usize,
}

/// True when the text matches one of the parts (case does not matter); an empty search matches all.
pub fn matches(search: &str, parts: &[&str]) -> bool {
    let search = search.trim().to_lowercase();
    search.is_empty()
        || parts
            .iter()
            .any(|part| part.to_lowercase().contains(&search))
}

/// The search box with the count at its right.
pub fn search_row(ui: &mut Ui, search: &mut String, hint: &str, count: &str) {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(12.0);
            widgets::hint(ui, count);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let width = ui.available_width();
                let found = Input::new(search).placeholder(hint).width(width).show(ui);
                ui.ctx()
                    .accesskit_node_builder(found.id, |node| node.set_label(hint));
            });
        });
    });
}

/// The add row: a box and a button. True when the admin asked to add what is typed.
fn add_row(ui: &mut Ui, input: &mut ListInput, spec: &Spec<'_>, full: bool) -> bool {
    let t = tokens(ui.ctx());
    let mut add = false;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        let button = Btn::new(spec.add_label).small().primary();
        let room =
            ui.available_width() - button.natural_width(ui) - ui.spacing().item_spacing.x - 12.0;
        let typed = Input::new(&mut input.add)
            .placeholder(spec.add_hint)
            .width(room)
            .show(ui);
        if typed.changed() {
            input.note.clear();
        }
        ui.ctx()
            .accesskit_node_builder(typed.id, |node| node.set_label(spec.add_name));
        let enter = typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ready = !input.add.trim().is_empty() && !full;
        let clicked = ui
            .add_enabled_ui(ready, |ui| button.show(ui).clicked())
            .inner;
        add = ready && (clicked || enter);
    });
    let line = if !input.note.is_empty() {
        input.note.as_str()
    } else if full {
        spec.full
    } else {
        ""
    };
    if !line.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            widgets::paragraph(ui, line, Weight::Regular, t.s.hint, t.c.danger_text, 1.25);
        });
    }
    ui.add_space(6.0);
    add
}

/// The card on the page and, when asked for, the window with every row. `total` counts what the
/// cap is about, `rows` is how many rows `paint` can draw (its height is [`ROW`]); `visible` are the
/// positions the search lets through in the window. True when the admin asked to add the typed text.
pub fn list_card(
    ui: &mut Ui,
    input: &mut ListInput,
    spec: &Spec<'_>,
    total: usize,
    rows: usize,
    visible: &[usize],
    mut paint: impl FnMut(&mut Ui, usize),
) -> bool {
    let full = total >= spec.cap;
    let count = trn(spec.noun, spec.cap as u64, &[("total", &total)]);
    let mut add = false;
    kit::group(ui, |ui| {
        add = add_row(ui, input, spec, full);
        for at in 0..rows.min(spec.first) {
            kit::separator(ui);
            paint(ui, at);
        }
        kit::separator(ui);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            widgets::hint(ui, &count);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                if Btn::new(tr("lists.view_all")).small().show(ui).clicked() {
                    input.open = true;
                }
            });
        });
        ui.add_space(4.0);
    });
    if input.open {
        let (window_add, done) = window(ui.ctx(), input, spec, &count, full, visible, &mut paint);
        add |= window_add;
        if done {
            input.open = false;
            input.search.clear();
        }
    }
    add
}

/// The window with every row. Returns whether the admin asked to add, and whether it is done.
fn window(
    ctx: &egui::Context,
    input: &mut ListInput,
    spec: &Spec<'_>,
    count: &str,
    full: bool,
    visible: &[usize],
    paint: &mut impl FnMut(&mut Ui, usize),
) -> (bool, bool) {
    let mut add = false;
    let shown = if input.search.trim().is_empty() {
        count.to_owned()
    } else {
        trn("lists.found", visible.len() as u64, &[])
    };
    let ((), done, closed, dismissed) = widgets::dialog_parts(
        ctx,
        spec.id,
        640.0,
        spec.title,
        false,
        |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            kit::group(ui, |ui| {
                add = add_row(ui, input, spec, full);
                kit::separator(ui);
                ui.add_space(6.0);
                search_row(ui, &mut input.search, spec.search_hint, &shown);
                ui.add_space(6.0);
                kit::separator(ui);
                ScrollArea::vertical()
                    .id_salt(spec.id)
                    .max_height(WINDOW_LIST)
                    .auto_shrink([false, true])
                    .show_rows(ui, ROW, visible.len(), |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for at in range {
                            paint(ui, visible[at]);
                            kit::row_line(ui);
                        }
                    });
            });
        },
        |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                Btn::new(tr("common.done")).primary().show(ui).clicked()
            })
            .inner
        },
        true,
    );
    (add, done || closed || dismissed)
}
