mod disk;
mod rdb;
mod fs;
mod gui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("AmiPartED — Amiga RDB Partition Editor")
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };

    eframe::run_native(
        "AmiPartED",
        options,
        Box::new(|_cc| Ok(Box::new(gui::AmiPartEd::default()))),
    )
}
