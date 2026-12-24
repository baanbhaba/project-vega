# Vega — File Manager for Linux

> A GPU-accelerated file manager built in **Rust (2024 Edition) + Slint 1.9**.  
> Native Linux file manager without KDE or Electron dependencies.

---

## Overview

**Vega** (`vega` v0.1.0) is a native Linux file manager combining a hardware-accelerated Slint UI with a multi-threaded Rust systems backend. It uses `rayon` for parallel directory statting, `flume` for lock-free streaming to the UI, `notify` for real-time `inotify` updates, `git2` (`libgit2`) for zero-subprocess Git status, and `nucleo-matcher` for instant fuzzy filtering.

---

## Tech Stack & Dependencies

| Layer | Technology / Crate |
|---|---|
| Language | **Rust** (Edition 2024) |
| UI Framework | **Slint 1.9** (`slint`, `slint-build`) |
| Async / Threading | `tokio` (full), `rayon`, `crossbeam`, `flume`, `parking_lot` |
| Filesystem & Watching | `notify` (v8), `walkdir`, `dunce`, `trash` (Freedesktop Trash), `open` (`xdg-open`), `dirs-next` |
| Git Integration | `git2` (v0.20, `default-features = false`) |
| Fuzzy Search & Regex | `nucleo-matcher`, `regex` |
| Archives | `zip`, `tar`, `flate2`, `xz2`, `zstd`, `bzip2` |
| Checksums | `blake3`, `sha2`, `md-5`, `hex` |
| Serialization & Logging | `serde`, `serde_json`, `toml`, `log`, `env_logger`, `anyhow` |
| Formatting & MIME | `humansize`, `chrono`, `infer`, `libc`, `once_cell` |

---

## Directory Structure

```
project-vega/
├── Cargo.toml                  # Package manifest, dependencies, and build profiles
├── Cargo.lock                  # Locked dependency versions
├── README.md                   # Project documentation
├── ROADMAP.md                  # Architecture notes, verified fixes, and roadmap
├── SPEC.md                     # Detailed architectural specification
├── VEGA_ULTIMATE_SPEC.md       # Extended architectural specification
├── ui/
│   └── main.slint              # Slint GPU UI definition (dark OLED theme, FileRow, ContextMenuItem, MainWindow)
└── src/
    ├── main.rs                 # App entry point, AppState, Slint callbacks, navigation & debounced activation
    ├── core/
    │   ├── mod.rs
    │   ├── entry.rs            # FileEntry, FileCategory, GitStatus, and metadata extraction
    │   ├── scanner.rs          # Streaming parallel directory scanner (ScanConfig, ScanEvent, SortBy, SortDir)
    │   ├── watcher.rs          # Real-time inotify watcher (WatchEvent, 50ms poll/debounce)
    │   ├── filter.rs           # Instant fuzzy_filter (substring fast-path + nucleo-matcher) & extension filter
    │   ├── git.rs              # Cached libgit2 status reader (get_repo_status, find_repo_root, invalidate_cache)
    │   └── tags.rs             # Non-invasive JSON sidecar tag & Kanban store (~/.local/share/vega/tags/)
    ├── ops/
    │   ├── mod.rs
    │   ├── fileops.rs          # Parallel copy_files, move_files (with Progress/OpResult), trash, delete
    │   ├── archive.rs          # ArchiveFormat extract/compress (.zip, .tar.gz, .tar.zst, .tar.bz2, .tar.xz)
    │   ├── checksum.rs         # checksum_file (BLAKE3, SHA256, MD5) & files_are_equal
    │   └── rename.rs           # Regex bulk rename engine (preview_rename, apply_rename, {n} counters)
    └── utils/
        ├── mod.rs
        ├── human.rs            # format_bytes, format_modified, recency_score
        └── paths.rs            # expand_tilde, collapse_home, breadcrumbs, xdg_places
```

---

## Architecture & Key Modules

- **UI Layer ([`ui/main.slint`](file:///home/baanbhaba/projects/project-vega/ui/main.slint))**: Defines `MainWindow`, `Palette` (OLED dark theme with category and Git status colors), `EntryData`, `PlaceData`, `FileRow`, and `ContextMenuItem`.
- **Application State & Wiring ([`src/main.rs`](file:///home/baanbhaba/projects/project-vega/src/main.rs))**:
  - Registers Wayland/XDG app ID `Vega` via `slint::set_xdg_app_id("Vega")`.
  - Manages `AppState` (current directory, history stack, sort/filter state, `AtomicBool` scan cancellation token, `WatcherHandle`, and `ClipboardItem` for Copy/Cut) behind `parking_lot::Mutex`.
  - Debounces entry activation (300ms) and opens files via `open::that` (falling back to `kitty -e nvim`).
- **Core Engine (`src/core/`)**:
  - `scanner.rs`: Streams `ScanEvent::Entries` batches over a bounded `flume` channel so the UI renders immediately without waiting for full directory traversal.
  - `watcher.rs`: Uses `notify::RecommendedWatcher` (non-recursive) to emit `WatchEvent`s (`Created`, `Modified`, `Removed`, `Renamed`).
  - `git.rs`: Uses `git2::Repository` with a `Lazy<Mutex<HashMap<PathBuf, RepoCache>>>` cache to resolve branch names and per-file `GitStatus` without spawning `git` subprocesses.
  - `filter.rs`: Runs a lowercase substring fast-path before falling back to `nucleo_matcher`.
  - `tags.rs`: Stores `FileTags` (color, Kanban stage, labels) as hashed JSON files in `~/.local/share/vega/tags/`.
- **Operations (`src/ops/`)**:
  - `fileops.rs`: Streams `OpResult::Progress` for copy/move operations with cancellation support.
  - `archive.rs`: Supports `.zip`, `.tar.gz`/`.tgz`, `.tar.zst`/`.tzst`, `.tar.bz2`/`.tbz2`, and `.tar.xz`/`.txz`.
  - `checksum.rs`: Computes BLAKE3, SHA-256, and MD5 digests using a 1 MB buffer.
  - `rename.rs`: Provides `preview_rename` and `apply_rename` with regex capture groups and `{n}` counter formatting.

---

## Setup, Build & Run

### System Dependencies (Fedora)

```bash
sudo dnf install -y fontconfig-devel freetype-devel libxkbcommon-devel \
     wayland-devel mesa-libGL-devel libinput-devel
```

### Build & Run

```bash
# Build debug (dev profile uses opt-level = 1)
cargo build

# Build optimized release (opt-level = 3, thin LTO, stripped, panic = abort)
cargo build --release

# Run
./target/release/vega

# Run in a specific directory (filters out "%U" / "%u" from desktop launchers)
./target/release/vega /path/to/dir

# Run with logging enabled (uses env_logger)
RUST_LOG=info ./target/release/vega
```

---

## License

MIT
