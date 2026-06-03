pub mod actions;
pub mod dialogs;

use std::rc::Rc;
use std::cell::{Cell, RefCell};

use glib::clone;
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow,
    Box as GtkBox, Button, Label, ListBox, ListBoxRow,
    Orientation, Paned, PolicyType, PopoverMenuBar,
    ScrolledWindow, SelectionMode, Separator, Stack,
    gio, glib,
};

use crate::disk::{DiskAccess, physical::DriveInfo};
use crate::rdb::RdbDisk;
use crate::fs::{DirEntry, FileSystem};
use crate::rdb::blocks::dos_type_name;

// ── Application state ─────────────────────────────────────────────────────────

pub struct AppState {
    pub disk: Option<Box<dyn DiskAccess>>,
    pub rdb: Option<RdbDisk>,
    pub active_partition: Option<usize>,
    pub fs: Option<Box<dyn FileSystem>>,
    pub dir_stack: Vec<(u64, String)>,
    pub dir_entries: Vec<DirEntry>,
    pub selected_entry: Option<usize>,
    pub status: String,
    pub last_error: Option<String>,
    pub physical_drives: Vec<DriveInfo>,

    // Form scratch fields (shared by dialog callers)
    pub new_part_name: String,
    pub new_part_low_cyl: String,
    pub new_part_high_cyl: String,
    pub new_part_dos_type: String,
    pub new_part_boot_pri: String,
    pub resize_high_cyl: String,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            disk: None,
            rdb: None,
            active_partition: None,
            fs: None,
            dir_stack: Vec::new(),
            dir_entries: Vec::new(),
            selected_entry: None,
            status: "No disk loaded. Open an image or physical drive to begin.".to_string(),
            last_error: None,
            physical_drives: crate::disk::list_physical_drives(),
            new_part_name: String::new(),
            new_part_low_cyl: String::new(),
            new_part_high_cyl: String::new(),
            new_part_dos_type: "FFS".to_string(),
            new_part_boot_pri: "0".to_string(),
            resize_high_cyl: String::new(),
        }
    }
}

impl AppState {
    pub fn set_status(&mut self, s: impl Into<String>) {
        self.status = s.into();
    }

    pub fn set_error(&mut self, e: impl std::fmt::Display) {
        self.last_error = Some(e.to_string());
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.last_error.take()
    }

    pub fn refresh_dir(&mut self) {
        let key = self.dir_stack.last().map(|(k, _)| *k);
        if let (Some(fs), Some(key)) = (self.fs.as_mut(), key) {
            match fs.list_dir(key) {
                Ok(entries) => {
                    self.dir_entries = entries;
                    self.selected_entry = None;
                }
                Err(e) => self.set_error(e),
            }
        }
    }

    pub fn navigate_into(&mut self, entry: &DirEntry) {
        if !entry.is_dir {
            return;
        }
        self.dir_stack.push((entry.key, entry.name.clone()));
        self.refresh_dir();
    }

    pub fn navigate_up(&mut self) {
        if self.dir_stack.len() > 1 {
            self.dir_stack.pop();
            self.refresh_dir();
        }
    }
}

// ── Widget reference bundle (all GTK objects are cheaply cloneable) ───────────

#[derive(Clone)]
pub struct AppWidgets {
    pub window: ApplicationWindow,
    // Sidebar – disk info
    pub disk_name_label: Label,
    pub disk_size_label: Label,
    pub disk_ro_label: Label,
    // Sidebar – physical drives
    pub drives_section: GtkBox,
    pub drives_list: ListBox,
    // Sidebar – partitions
    pub partition_list: ListBox,
    pub resize_btn: Button,
    pub delete_btn: Button,
    pub save_rdb_btn: Button,
    // Right-hand content stack
    pub content_stack: Stack,
    // Partition-detail page (rebuilt on every load)
    pub detail_content: GtkBox,
    // File-browser page
    pub file_header: Label,
    pub breadcrumb_label: Label,
    pub file_list: ListBox,
    pub export_btn: Button,
    // Status bar
    pub status_label: Label,
    // Guard against re-entrant signal firing during programmatic UI updates
    pub refreshing: Rc<Cell<bool>>,
}

pub type StateHandle = Rc<RefCell<AppState>>;

// ── Entry point ───────────────────────────────────────────────────────────────

pub fn run() {
    let app = Application::builder()
        .application_id("net.mattbarker.AmiPartED")
        .build();

    app.connect_activate(|gtk_app| {
        let state: StateHandle = Rc::new(RefCell::new(AppState::default()));
        build_ui(gtk_app, state);
    });

    app.run();
}

// ── UI construction ───────────────────────────────────────────────────────────

fn build_ui(app: &Application, state: StateHandle) {
    // ── Quit action (app-level) ───────────────────────────────────────────────
    let quit_action = gio::SimpleAction::new("quit", None);
    quit_action.connect_activate(clone!(@weak app => move |_, _| app.quit()));
    app.add_action(&quit_action);
    app.set_accels_for_action("app.quit", &["<Primary>q"]);

    // ── Menu model ────────────────────────────────────────────────────────────
    let menubar_model = gio::Menu::new();

    let file_menu = gio::Menu::new();
    file_menu.append(Some("Open image\u{2026}"), Some("win.open-image"));
    file_menu.append(Some("New image\u{2026}"), Some("win.new-image"));
    file_menu.append(Some("Quit"), Some("app.quit"));
    menubar_model.append_submenu(Some("File"), &file_menu);

    let part_menu = gio::Menu::new();
    part_menu.append(Some("New partition\u{2026}"), Some("win.new-partition"));
    part_menu.append(Some("Resize\u{2026}"), Some("win.resize-partition"));
    part_menu.append(Some("Delete"), Some("win.delete-partition"));
    menubar_model.append_submenu(Some("Partition"), &part_menu);

    let fs_menu = gio::Menu::new();
    fs_menu.append(Some("Import file\u{2026}"), Some("win.import-file"));
    fs_menu.append(Some("Export file\u{2026}"), Some("win.export-file"));
    fs_menu.append(Some("New directory\u{2026}"), Some("win.new-directory"));
    fs_menu.append(Some("Delete"), Some("win.delete-entry"));
    menubar_model.append_submenu(Some("File system"), &fs_menu);

    let menubar = PopoverMenuBar::from_model(Some(&menubar_model));

    // ── Sidebar ───────────────────────────────────────────────────────────────
    let sidebar = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(6)
        .margin_start(10)
        .margin_end(10)
        .margin_top(10)
        .margin_bottom(10)
        .build();

    let disk_heading = Label::builder()
        .label("Disk")
        .halign(Align::Start)
        .build();
    disk_heading.add_css_class("heading");
    sidebar.append(&disk_heading);

    let disk_name_label = Label::builder()
        .label("No disk loaded")
        .halign(Align::Start)
        .wrap(true)
        .build();
    let disk_size_label = Label::builder()
        .label("")
        .halign(Align::Start)
        .build();
    disk_size_label.add_css_class("dim-label");
    let disk_ro_label = Label::builder()
        .label("Read-only")
        .halign(Align::Start)
        .visible(false)
        .build();
    disk_ro_label.add_css_class("warning");
    sidebar.append(&disk_name_label);
    sidebar.append(&disk_size_label);
    sidebar.append(&disk_ro_label);

    sidebar.append(&Separator::new(Orientation::Horizontal));

    // Physical drives subsection (hidden when empty)
    let drives_section = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(2)
        .visible(false)
        .build();
    let drives_heading = Label::builder()
        .label("Physical drives")
        .halign(Align::Start)
        .build();
    drives_heading.add_css_class("dim-label");
    drives_section.append(&drives_heading);
    let drives_list = ListBox::builder()
        .selection_mode(SelectionMode::None)
        .build();
    drives_list.add_css_class("boxed-list");
    drives_section.append(&drives_list);
    sidebar.append(&drives_section);

    let part_heading = Label::builder()
        .label("Partitions")
        .halign(Align::Start)
        .build();
    part_heading.add_css_class("heading");
    sidebar.append(&part_heading);

    let partition_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .build();
    partition_list.add_css_class("boxed-list");
    let part_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(PolicyType::Never)
        .min_content_height(80)
        .build();
    part_scroll.set_child(Some(&partition_list));
    sidebar.append(&part_scroll);

    let part_btns = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(4)
        .build();
    let new_part_btn = Button::builder()
        .label("New\u{2026}")
        .hexpand(true)
        .sensitive(false)
        .build();
    let resize_btn = Button::builder()
        .label("Resize\u{2026}")
        .hexpand(true)
        .sensitive(false)
        .build();
    let delete_btn = Button::builder()
        .label("Delete")
        .hexpand(true)
        .sensitive(false)
        .build();
    delete_btn.add_css_class("destructive-action");
    part_btns.append(&new_part_btn);
    part_btns.append(&resize_btn);
    part_btns.append(&delete_btn);
    sidebar.append(&part_btns);

    sidebar.append(&Separator::new(Orientation::Horizontal));

    let save_rdb_btn = Button::builder()
        .label("Save RDB to disk")
        .sensitive(false)
        .build();
    sidebar.append(&save_rdb_btn);

    let sidebar_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .min_content_width(230)
        .max_content_width(340)
        .build();
    sidebar_scroll.set_child(Some(&sidebar));

    // ── Right-hand content stack ──────────────────────────────────────────────

    let content_stack = Stack::builder().build();

    // Welcome page
    let welcome_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .halign(Align::Center)
        .valign(Align::Center)
        .spacing(8)
        .build();
    let welcome_label = Label::builder()
        .label("Open a disk image or physical drive to begin")
        .build();
    welcome_label.add_css_class("title-2");
    welcome_box.append(&welcome_label);
    content_stack.add_named(&welcome_box, Some("welcome"));

    // Partition detail page
    let detail_content = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .margin_start(14)
        .margin_end(14)
        .margin_top(14)
        .margin_bottom(14)
        .build();
    let detail_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .build();
    detail_scroll.set_child(Some(&detail_content));
    content_stack.add_named(&detail_scroll, Some("partition_detail"));

    // File browser page
    let fb_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(4)
        .margin_start(10)
        .margin_end(10)
        .margin_top(10)
        .margin_bottom(10)
        .build();

    let fb_header_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(4)
        .build();
    let file_header = Label::builder()
        .label("")
        .halign(Align::Start)
        .hexpand(true)
        .build();
    file_header.add_css_class("title-3");
    fb_header_row.append(&file_header);

    let fb_action_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(4)
        .halign(Align::End)
        .build();
    let import_btn = Button::builder().label("Import\u{2026}").build();
    let export_btn = Button::builder()
        .label("Export\u{2026}")
        .sensitive(false)
        .build();
    let new_dir_btn = Button::builder().label("New dir\u{2026}").build();
    fb_action_box.append(&import_btn);
    fb_action_box.append(&export_btn);
    fb_action_box.append(&new_dir_btn);
    fb_header_row.append(&fb_action_box);
    fb_box.append(&fb_header_row);

    let breadcrumb_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(4)
        .build();
    let up_btn = Button::builder()
        .icon_name("go-up-symbolic")
        .build();
    let breadcrumb_label = Label::builder()
        .label("/")
        .halign(Align::Start)
        .build();
    breadcrumb_row.append(&up_btn);
    breadcrumb_row.append(&breadcrumb_label);
    fb_box.append(&breadcrumb_row);
    fb_box.append(&Separator::new(Orientation::Horizontal));

    let file_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .build();
    let file_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .build();
    file_scroll.set_child(Some(&file_list));
    fb_box.append(&file_scroll);
    content_stack.add_named(&fb_box, Some("file_browser"));

    content_stack.set_visible_child_name("welcome");

    // ── Main layout ───────────────────────────────────────────────────────────
    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .position(280)
        .build();
    paned.set_start_child(Some(&sidebar_scroll));
    paned.set_end_child(Some(&content_stack));

    let status_label = Label::builder()
        .label("No disk loaded. Open an image or physical drive to begin.")
        .halign(Align::Start)
        .margin_start(10)
        .margin_end(10)
        .margin_top(4)
        .margin_bottom(4)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    status_label.add_css_class("dim-label");

    let main_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .build();
    main_box.append(&menubar);
    main_box.append(&paned);
    main_box.append(&Separator::new(Orientation::Horizontal));
    main_box.append(&status_label);

    // ── Window ────────────────────────────────────────────────────────────────
    let window = ApplicationWindow::builder()
        .application(app)
        .title("AmiPartED \u{2014} Amiga RDB Partition Editor")
        .default_width(1100)
        .default_height(700)
        .build();
    window.set_child(Some(&main_box));

    let widgets = AppWidgets {
        window: window.clone(),
        disk_name_label,
        disk_size_label,
        disk_ro_label,
        drives_section,
        drives_list,
        partition_list: partition_list.clone(),
        resize_btn: resize_btn.clone(),
        delete_btn: delete_btn.clone(),
        save_rdb_btn: save_rdb_btn.clone(),
        content_stack,
        detail_content,
        file_header,
        breadcrumb_label,
        file_list: file_list.clone(),
        export_btn: export_btn.clone(),
        status_label,
        refreshing: Rc::new(Cell::new(false)),
    };

    // ── Wire up actions ───────────────────────────────────────────────────────
    actions::connect_window_actions(&window, &state, &widgets);

    // Partition list – clicking a row mounts it.
    // Guard with `refreshing` so programmatic select_row() calls during
    // refresh_ui don't re-enter this handler while state is already borrowed.
    partition_list.connect_row_selected(clone!(@strong state, @strong widgets => move |_, row| {
        if widgets.refreshing.get() { return; }
        let Some(row) = row else { return };
        let idx = row.index() as usize;
        state.borrow_mut().action_mount_partition(idx);
        if let Some(err) = state.borrow_mut().take_error() {
            dialogs::show_error(&widgets.window, &err);
        }
        refresh_ui(&state.borrow(), &widgets);
    }));

    // Sidebar partition action buttons
    new_part_btn.connect_clicked(clone!(@strong state, @strong widgets => move |_| {
        dialogs::show_new_partition(&widgets.window, &state, &widgets);
    }));

    resize_btn.connect_clicked(clone!(@strong state, @strong widgets => move |_| {
        let high = state.borrow().active_partition
            .and_then(|i| state.borrow().rdb.as_ref().map(|r| r.partitions[i].high_cyl.to_string()))
            .unwrap_or_default();
        state.borrow_mut().resize_high_cyl = high;
        dialogs::show_resize_partition(&widgets.window, &state, &widgets);
    }));

    delete_btn.connect_clicked(clone!(@strong state, @strong widgets => move |_| {
        state.borrow_mut().action_delete_partition();
        if let Some(err) = state.borrow_mut().take_error() {
            dialogs::show_error(&widgets.window, &err);
        }
        refresh_ui(&state.borrow(), &widgets);
    }));

    save_rdb_btn.connect_clicked(clone!(@strong state, @strong widgets => move |_| {
        state.borrow_mut().action_save_rdb();
        if let Some(err) = state.borrow_mut().take_error() {
            dialogs::show_error(&widgets.window, &err);
        }
        refresh_ui(&state.borrow(), &widgets);
    }));

    // File browser buttons
    up_btn.connect_clicked(clone!(@strong state, @strong widgets => move |_| {
        state.borrow_mut().navigate_up();
        if let Some(err) = state.borrow_mut().take_error() {
            dialogs::show_error(&widgets.window, &err);
        }
        refresh_ui(&state.borrow(), &widgets);
    }));

    import_btn.connect_clicked(clone!(@strong state, @strong widgets => move |_| {
        actions::action_import_file(Rc::clone(&state), widgets.clone());
    }));

    export_btn.connect_clicked(clone!(@strong state, @strong widgets => move |_| {
        actions::action_export_file(Rc::clone(&state), widgets.clone());
    }));

    new_dir_btn.connect_clicked(clone!(@strong state, @strong widgets => move |_| {
        let w = widgets.clone();
        let s = Rc::clone(&state);
        dialogs::show_input_dialog(
            &widgets.window,
            "New Directory",
            "Directory name:",
            move |name| {
                if name.is_empty() { return; }
                s.borrow_mut().action_new_directory(&name);
                if let Some(err) = s.borrow_mut().take_error() {
                    dialogs::show_error(&w.window, &err);
                }
                refresh_ui(&s.borrow(), &w);
            },
        );
    }));

    // File list – click selects, double-click enters directory
    file_list.connect_row_activated(clone!(@strong state, @strong widgets => move |_, row| {
        let idx = row.index() as usize;
        let entry = state.borrow().dir_entries.get(idx).cloned();
        if let Some(entry) = entry {
            if entry.is_dir {
                state.borrow_mut().navigate_into(&entry);
                if let Some(err) = state.borrow_mut().take_error() {
                    dialogs::show_error(&widgets.window, &err);
                }
                refresh_ui(&state.borrow(), &widgets);
            }
        }
    }));

    file_list.connect_row_selected(clone!(@strong state, @strong widgets => move |_, row| {
        if widgets.refreshing.get() { return; }
        state.borrow_mut().selected_entry = row.map(|r| r.index() as usize);
        let has_sel = state.borrow().selected_entry.is_some();
        widgets.export_btn.set_sensitive(has_sel);
        // Update win.export-file and win.delete-entry action sensitivity
        if let Some(action) = widgets.window.lookup_action("export-file") {
            if let Some(sa) = action.downcast_ref::<gio::SimpleAction>() {
                sa.set_enabled(has_sel);
            }
        }
        if let Some(action) = widgets.window.lookup_action("delete-entry") {
            if let Some(sa) = action.downcast_ref::<gio::SimpleAction>() {
                sa.set_enabled(has_sel);
            }
        }
    }));

    // Initial render
    refresh_ui(&state.borrow(), &widgets);
    window.present();
}

// ── Refresh all dynamic UI from current state ─────────────────────────────────

pub fn refresh_ui(state: &AppState, w: &AppWidgets) {
    // Block re-entrant signal handlers for the duration of this update
    w.refreshing.set(true);

    // Disk info
    if let Some(disk) = &state.disk {
        w.disk_name_label.set_text(disk.label());
        let mb = disk.sector_count() * 512 / (1024 * 1024);
        w.disk_size_label.set_text(&format!("{mb} MB \u{2014} {} sectors", disk.sector_count()));
        w.disk_ro_label.set_visible(!disk.is_writable());
    } else {
        w.disk_name_label.set_text("No disk loaded");
        w.disk_size_label.set_text("");
        w.disk_ro_label.set_visible(false);
    }

    // Physical drives list
    if state.physical_drives.is_empty() {
        w.drives_section.set_visible(false);
    } else {
        w.drives_section.set_visible(true);
        clear_listbox(&w.drives_list);
        for drive in &state.physical_drives {
            let row_box = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(6)
                .margin_start(6)
                .margin_end(6)
                .margin_top(4)
                .margin_bottom(4)
                .build();
            let lbl = Label::builder()
                .label(&drive.label)
                .hexpand(true)
                .halign(Align::Start)
                .build();
            row_box.append(&lbl);
            let row = ListBoxRow::new();
            row.set_child(Some(&row_box));
            row.set_activatable(false);
            w.drives_list.append(&row);
        }
    }

    // Partition list
    clear_listbox(&w.partition_list);
    let has_rdb = state.rdb.is_some();
    if let Some(rdb) = &state.rdb {
        for (i, part) in rdb.partitions.iter().enumerate() {
            let text = format!(
                "{}: {} ({})\n{}\u{2013}{} cyl",
                i,
                part.drive_name,
                dos_type_name(part.dos_type),
                part.low_cyl,
                part.high_cyl,
            );
            let lbl = Label::builder()
                .label(&text)
                .halign(Align::Start)
                .margin_start(8)
                .margin_end(8)
                .margin_top(5)
                .margin_bottom(5)
                .build();
            let row = ListBoxRow::new();
            row.set_child(Some(&lbl));
            w.partition_list.append(&row);
        }
        if let Some(idx) = state.active_partition {
            if let Some(row) = w.partition_list.row_at_index(idx as i32) {
                w.partition_list.select_row(Some(&row));
            }
        }
    }

    // Sidebar button sensitivity
    let has_sel = state.active_partition.is_some();
    w.resize_btn.set_sensitive(has_sel);
    w.delete_btn.set_sensitive(has_sel);
    w.save_rdb_btn.set_sensitive(has_rdb);

    // Menu action sensitivity
    set_action_enabled(&w.window, "new-partition", has_rdb);
    set_action_enabled(&w.window, "resize-partition", has_sel);
    set_action_enabled(&w.window, "delete-partition", has_sel);
    let has_fs = state.fs.is_some();
    set_action_enabled(&w.window, "import-file", has_fs);
    set_action_enabled(&w.window, "export-file", has_fs && state.selected_entry.is_some());
    set_action_enabled(&w.window, "new-directory", has_fs);
    set_action_enabled(&w.window, "delete-entry", has_fs && state.selected_entry.is_some());

    // Content stack
    if state.fs.is_some() {
        w.content_stack.set_visible_child_name("file_browser");
        refresh_file_browser(state, w);
    } else if has_rdb {
        w.content_stack.set_visible_child_name("partition_detail");
        refresh_partition_detail(state, w);
    } else {
        w.content_stack.set_visible_child_name("welcome");
    }

    // Status bar
    w.status_label.set_text(&state.status);

    w.refreshing.set(false);
}

fn refresh_partition_detail(state: &AppState, w: &AppWidgets) {
    clear_box(&w.detail_content);
    let Some(rdb) = &state.rdb else { return };

    let heading = Label::builder()
        .label("Partition details")
        .halign(Align::Start)
        .build();
    heading.add_css_class("title-2");
    w.detail_content.append(&heading);

    let hint = Label::builder()
        .label("Select a partition from the left panel to mount it.")
        .halign(Align::Start)
        .build();
    hint.add_css_class("dim-label");
    w.detail_content.append(&hint);
    w.detail_content.append(&Separator::new(Orientation::Horizontal));

    // RDB info grid
    let grid = gtk4::Grid::builder()
        .column_spacing(24)
        .row_spacing(4)
        .build();
    let info_rows: &[(&str, String)] = &[
        ("Cylinders", rdb.rdb.cylinders.to_string()),
        ("Heads", rdb.rdb.heads.to_string()),
        ("Sectors/track", rdb.rdb.sectors.to_string()),
        ("Total size", {
            let mb = rdb.rdb.total_sectors() * 512 / (1024 * 1024);
            format!("{mb} MB")
        }),
    ];
    for (row, (key, val)) in info_rows.iter().enumerate() {
        let k = Label::builder().label(*key).halign(Align::Start).build();
        k.add_css_class("dim-label");
        let v = Label::builder().label(val).halign(Align::Start).build();
        grid.attach(&k, 0, row as i32, 1, 1);
        grid.attach(&v, 1, row as i32, 1, 1);
    }
    if !rdb.rdb.disk_product.is_empty() {
        let k = Label::builder().label("Product").halign(Align::Start).build();
        k.add_css_class("dim-label");
        let v = Label::builder()
            .label(&rdb.rdb.disk_product)
            .halign(Align::Start)
            .build();
        grid.attach(&k, 0, info_rows.len() as i32, 1, 1);
        grid.attach(&v, 1, info_rows.len() as i32, 1, 1);
    }
    w.detail_content.append(&grid);
    w.detail_content.append(&Separator::new(Orientation::Horizontal));

    let tbl_heading = Label::builder()
        .label("Partition table")
        .halign(Align::Start)
        .build();
    tbl_heading.add_css_class("title-3");
    w.detail_content.append(&tbl_heading);

    if rdb.partitions.is_empty() {
        let empty = Label::builder()
            .label("No partitions — use Partition \u{2192} New partition to create one.")
            .halign(Align::Start)
            .build();
        empty.add_css_class("dim-label");
        w.detail_content.append(&empty);
        return;
    }

    let cyl_blocks = rdb.cyl_blocks();
    let tbl = gtk4::Grid::builder()
        .column_spacing(24)
        .row_spacing(4)
        .build();

    for (col, header) in ["Name", "Type", "Low cyl", "High cyl", "Size", "Boot pri"]
        .iter()
        .enumerate()
    {
        let lbl = Label::builder().label(*header).halign(Align::Start).build();
        lbl.add_css_class("heading");
        tbl.attach(&lbl, col as i32, 0, 1, 1);
    }

    for (row, part) in rdb.partitions.iter().enumerate() {
        let mb = part.size_bytes(cyl_blocks) / (1024 * 1024);
        let cells: &[String] = &[
            part.drive_name.clone(),
            dos_type_name(part.dos_type).to_string(),
            part.low_cyl.to_string(),
            part.high_cyl.to_string(),
            format!("{mb} MB"),
            part.boot_pri.to_string(),
        ];
        for (col, text) in cells.iter().enumerate() {
            let lbl = Label::builder().label(text).halign(Align::Start).build();
            tbl.attach(&lbl, col as i32, (row + 1) as i32, 1, 1);
        }
    }
    w.detail_content.append(&tbl);
}

fn refresh_file_browser(state: &AppState, w: &AppWidgets) {
    // Header
    let part_name = state
        .active_partition
        .and_then(|i| state.rdb.as_ref().map(|r| r.partitions[i].drive_name.clone()))
        .unwrap_or_default();
    let fs_name = state
        .fs
        .as_ref()
        .map(|f| f.name().to_string())
        .unwrap_or_default();
    w.file_header.set_text(&format!("{part_name} [{fs_name}]"));

    // Breadcrumb
    let breadcrumb: String = state
        .dir_stack
        .iter()
        .map(|(_, n)| n.as_str())
        .collect::<Vec<_>>()
        .join(" / ");
    w.breadcrumb_label.set_text(&breadcrumb);

    // File list
    clear_listbox(&w.file_list);

    if state.dir_entries.is_empty() {
        let row = ListBoxRow::new();
        let lbl = Label::builder()
            .label("(empty directory)")
            .halign(Align::Center)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        lbl.add_css_class("dim-label");
        row.set_child(Some(&lbl));
        row.set_activatable(false);
        w.file_list.append(&row);
        return;
    }

    for entry in &state.dir_entries {
        let row_box = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(12)
            .margin_start(8)
            .margin_end(8)
            .margin_top(4)
            .margin_bottom(4)
            .build();

        let icon = if entry.is_dir { "\u{1F4C1}" } else { "\u{1F4C4}" };
        let name_lbl = Label::builder()
            .label(&format!("{icon} {}", entry.name))
            .halign(Align::Start)
            .hexpand(true)
            .build();
        row_box.append(&name_lbl);

        let type_lbl = Label::builder()
            .label(if entry.is_dir { "Dir" } else { "File" })
            .halign(Align::Start)
            .width_chars(5)
            .build();
        type_lbl.add_css_class("dim-label");
        row_box.append(&type_lbl);

        let size_text = if entry.is_dir {
            "\u{2014}".to_string()
        } else {
            human_size(entry.size)
        };
        let size_lbl = Label::builder()
            .label(&size_text)
            .halign(Align::End)
            .width_chars(10)
            .build();
        size_lbl.add_css_class("dim-label");
        row_box.append(&size_lbl);

        let row = ListBoxRow::new();
        row.set_child(Some(&row_box));
        w.file_list.append(&row);
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn clear_listbox(lb: &ListBox) {
    while let Some(child) = lb.first_child() {
        lb.remove(&child);
    }
}

fn clear_box(b: &GtkBox) {
    while let Some(child) = b.first_child() {
        b.remove(&child);
    }
}

fn set_action_enabled(window: &ApplicationWindow, name: &str, enabled: bool) {
    if let Some(action) = window.lookup_action(name) {
        if let Some(sa) = action.downcast_ref::<gio::SimpleAction>() {
            sa.set_enabled(enabled);
        }
    }
}

fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}
