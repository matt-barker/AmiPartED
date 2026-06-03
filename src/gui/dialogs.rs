use std::rc::Rc;

use glib::clone;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Button, ComboBoxText, Entry,
    Label, Orientation,
    Box as GtkBox, gio, glib,
};

use super::{AppWidgets, StateHandle, refresh_ui};

// ── Error dialog ──────────────────────────────────────────────────────────────

pub fn show_error(parent: &ApplicationWindow, message: &str) {
    let dialog = gtk4::AlertDialog::builder()
        .message("Error")
        .detail(message)
        .modal(true)
        .build();
    dialog.show(Some(parent));
}

// ── Generic single-line text input dialog ─────────────────────────────────────

pub fn show_input_dialog(
    parent: &ApplicationWindow,
    title: &str,
    prompt: &str,
    on_confirm: impl Fn(String) + 'static,
) {
    let on_confirm = Rc::new(on_confirm);
    let win = gtk4::Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .default_width(320)
        .resizable(false)
        .build();

    let content = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_start(18)
        .margin_end(18)
        .margin_top(18)
        .margin_bottom(18)
        .build();

    content.append(&Label::builder().label(prompt).halign(Align::Start).build());
    let entry = Entry::new();
    content.append(&entry);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::builder().label("Cancel").build();
    let ok_btn = Button::builder().label("OK").build();
    ok_btn.add_css_class("suggested-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&ok_btn);
    content.append(&btn_row);

    win.set_child(Some(&content));

    cancel_btn.connect_clicked(clone!(@weak win => move |_| win.close()));

    ok_btn.connect_clicked(clone!(@strong on_confirm, @weak win, @weak entry => move |_| {
        let text = entry.text().to_string();
        on_confirm(text);
        win.close();
    }));

    entry.connect_activate(clone!(@strong on_confirm, @weak win, @weak entry => move |_| {
        let text = entry.text().to_string();
        on_confirm(text);
        win.close();
    }));

    win.present();
}

// ── New partition dialog ──────────────────────────────────────────────────────

pub fn show_new_partition(
    parent: &ApplicationWindow,
    state: &StateHandle,
    widgets: &AppWidgets,
) {
    let win = gtk4::Window::builder()
        .title("New Partition")
        .transient_for(parent)
        .modal(true)
        .default_width(340)
        .resizable(false)
        .build();

    let content = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_start(18)
        .margin_end(18)
        .margin_top(18)
        .margin_bottom(18)
        .build();

    let grid = gtk4::Grid::builder()
        .column_spacing(12)
        .row_spacing(8)
        .build();

    let name_entry = field_row(&grid, "Device name:", 0);
    let low_entry = field_row(&grid, "Low cylinder:", 1);
    let high_entry = field_row(&grid, "High cylinder:", 2);

    // DOS type combo
    grid.attach(
        &Label::builder()
            .label("DOS type:")
            .halign(Align::Start)
            .build(),
        0, 3, 1, 1,
    );
    let dos_combo = ComboBoxText::new();
    for t in &["OFS", "FFS", "FFS-INTL", "PFS3"] {
        dos_combo.append_text(t);
    }
    dos_combo.set_active(Some(1)); // FFS default
    grid.attach(&dos_combo, 1, 3, 1, 1);

    let boot_entry = field_row(&grid, "Boot priority:", 4);
    boot_entry.set_text("0");

    // Pre-fill from saved state
    {
        let s = state.borrow();
        name_entry.set_text(&s.new_part_name);
        low_entry.set_text(&s.new_part_low_cyl);
        high_entry.set_text(&s.new_part_high_cyl);
        boot_entry.set_text(&s.new_part_boot_pri);
    }

    content.append(&grid);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::builder().label("Cancel").build();
    let create_btn = Button::builder().label("Create").build();
    create_btn.add_css_class("suggested-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&create_btn);
    content.append(&btn_row);

    win.set_child(Some(&content));

    cancel_btn.connect_clicked(clone!(@weak win => move |_| win.close()));

    create_btn.connect_clicked(
        clone!(@weak win, @weak name_entry, @weak low_entry, @weak high_entry,
               @weak dos_combo, @weak boot_entry,
               @strong state, @strong widgets => move |_| {
            {
                let mut s = state.borrow_mut();
                s.new_part_name = name_entry.text().to_string();
                s.new_part_low_cyl = low_entry.text().to_string();
                s.new_part_high_cyl = high_entry.text().to_string();
                s.new_part_dos_type = dos_combo.active_text()
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "FFS".to_string());
                s.new_part_boot_pri = boot_entry.text().to_string();
            }
            state.borrow_mut().action_create_partition();
            if let Some(err) = state.borrow_mut().take_error() {
                show_error(&widgets.window, &err);
            } else {
                refresh_ui(&state.borrow(), &widgets);
                win.close();
            }
        }),
    );

    win.present();
}

// ── Resize partition dialog ───────────────────────────────────────────────────

pub fn show_resize_partition(
    parent: &ApplicationWindow,
    state: &StateHandle,
    widgets: &AppWidgets,
) {
    let win = gtk4::Window::builder()
        .title("Resize Partition")
        .transient_for(parent)
        .modal(true)
        .default_width(320)
        .resizable(false)
        .build();

    let content = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_start(18)
        .margin_end(18)
        .margin_top(18)
        .margin_bottom(18)
        .build();

    content.append(
        &Label::builder()
            .label("New high cylinder (inclusive):")
            .halign(Align::Start)
            .build(),
    );
    let entry = Entry::new();
    entry.set_text(&state.borrow().resize_high_cyl);
    content.append(&entry);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::builder().label("Cancel").build();
    let apply_btn = Button::builder().label("Apply").build();
    apply_btn.add_css_class("suggested-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&apply_btn);
    content.append(&btn_row);

    win.set_child(Some(&content));

    cancel_btn.connect_clicked(clone!(@weak win => move |_| win.close()));

    apply_btn.connect_clicked(
        clone!(@weak win, @weak entry,
               @strong state, @strong widgets => move |_| {
            state.borrow_mut().resize_high_cyl = entry.text().to_string();
            state.borrow_mut().action_resize_partition();
            if let Some(err) = state.borrow_mut().take_error() {
                show_error(&widgets.window, &err);
            } else {
                refresh_ui(&state.borrow(), &widgets);
                win.close();
            }
        }),
    );

    win.present();
}

// ── Helper: add a labelled entry row to a Grid ────────────────────────────────

fn field_row(grid: &gtk4::Grid, label: &str, row: i32) -> Entry {
    grid.attach(
        &Label::builder()
            .label(label)
            .halign(Align::Start)
            .build(),
        0, row, 1, 1,
    );
    let entry = Entry::new();
    grid.attach(&entry, 1, row, 1, 1);
    entry
}
