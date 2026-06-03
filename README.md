# AmiPartED

A cross-platform (Linux and Windows) GUI tool for reading and editing Amiga RDB (Rigid Disk Block) partitioned drives and disk images. Built in Rust using [egui](https://github.com/emilk/egui).

## Features

- Open Amiga disk images (`.hdf`, `.img`, `.rdsk`) or physical drives directly
- Read and write Amiga RDB partition tables (RDSK, PART, FSHD, LSEG blocks)
- Browse files on OFS, FFS, FFS-INTL, and FFS-DC partitions
- Read files from PFS3 partitions (write support coming)
- Import files from the host filesystem into a partition
- Export files from a partition to the host filesystem
- Create, edit, and resize partitions
- Create new blank disk images with an initialised RDB

## Supported Filesystems

| Filesystem | Read | Write |
|---|---|---|
| OFS (Old File System) | ✅ | ✅ |
| FFS (Fast File System) | ✅ | ✅ |
| FFS-INTL | ✅ | ✅ |
| PFS3 | ✅ | 🚧 planned |

## Building

Requires Rust 1.75+ and the standard toolchain.

```sh
git clone https://github.com/matt-barker/AmiPartED.git
cd AmiPartED
cargo build --release
```

The binary will be at `target/release/amiparted`.

### Linux dependencies

On most distributions the required system libraries (Wayland/X11, OpenGL) are already present. If not:

```sh
# Debian/Ubuntu
sudo apt install libgtk-3-dev libxkbcommon-dev

# Arch
sudo pacman -S gtk3 libxkbcommon
```

### Windows

No additional dependencies — builds with a standard `cargo build --release`.

## Usage

```sh
# Open the GUI
cargo run --release

# Or run the installed binary
amiparted
```

1. Use **File → Open image** to open an `.hdf` or `.img` file, or select a physical drive from the left panel.
2. The partition table is displayed in the left panel. Click a partition to mount it.
3. Browse, import, and export files using the central file browser or the **File system** menu.
4. Use **Partition → New partition** to add a partition, or **Resize** / **Delete** to modify existing ones.
5. Use **Save RDB to disk** (left panel) to write partition table changes back to the image or drive.

## Project structure

```
src/
  disk/       # DiskAccess trait, image file I/O, physical drive enumeration
  rdb/        # RDB parser and writer (RDSK/PART/FSHD/LSEG blocks)
  fs/         # OFS/FFS and PFS3 filesystem implementations
  gui/        # egui application, panels, dialogs, and action handlers
  main.rs
```

## Licence

MIT
