# Vega (`project-vega`) — Project Context

## Overview
**Vega** (`vega` v0.1.0) is a native Linux file manager built with **Rust (2024 Edition)** and **Slint 1.9**. It combines a hardware-accelerated Slint UI with a multi-threaded Rust systems backend (`rayon`, `flume`, `notify`, `git2`, `nucleo-matcher`, `parking_lot`).

## Architecture & Key Files

### UI Layer
- `ui/main.slint` — Complete Slint UI:
  - Reactive `Theme` global supporting 5 color schemes (`obsidian`, `catppuccin`, `nord`, `gruvbox`, `light`), 3 row densities (`compact` 28px, `comfortable` 36px, `spacious` 44px), and `zoom-scale` (`0.75x`–`1.8x` via `Ctrl++`, `Ctrl+-`, `Ctrl+0`, `Ctrl+Scroll`).
  - Vector `Path` `Icon` component (`24x24` viewbox) for toolbar, sidebar, file rows, and context menus.
  - `Sidebar`: filter search (`Ctrl+F`), **Pinned** drop-target section (`+ Pin`, drag-and-drop folder pinning, unpin `×`), and **Places & Drives** (right-click context menu: Open, Pin/Unpin, Move Up, Move Down, Open in Terminal, Hide from Places).
  - `FileRow` + `ListView`: multi-select (`Ctrl+Click`, `Shift+Click`, `Ctrl+A`, `Ctrl+Shift+A`, `Space`, `Shift+Up/Down/Home/End`, translucent theme-synced marquee lasso), drag-and-drop move into folders, folder custom colors, and inline image thumbnails.
  - Right-click context menus for both item targets (Open, View/Extract Archive, Pin, Folder Color swatches, Rename, Copy, Cut, Paste, Duplicate, Create Symlink, Copy Path, Properties, Trash, Permanent Delete) and empty list background (New Folder, New File, Paste, Refresh, Toggle Hidden, Open Terminal Here, Open Folder as Root via `pkexec`).
  - Right-hand **Preview** pane (`Ctrl+P`): image preview, code/text preview, folder item count, and metadata.
  - **Preferences** 2-pane modal (`Ctrl+,`): Appearance, Behavior (`folders_first`, `single_click_open`, `confirm_delete`, `terminal_cmd`, `editor_cmd`, `default_dir`), and Sidebar & Places reset.
  - **Archive Viewer & Extractor** modal: lists `.zip`, `.rar`, `.tar.gz`, `.tar.zst`, `.tar.bz2`, `.tar.xz` contents with **Extract Here** and **Extract to Subfolder**.
  - **System-Wide Fuzzy Search** modal (`Ctrl+Shift+F` or toolbar `Find`): `nucleo-matcher` search across `$HOME`, `/run/media/$USER`, and `/mnt`.

### Backend (`src/`)
- `src/lib.rs` & `src/main.rs` — App state (`AppState`), Slint callbacks, in-place `VecModel` selection updates, `std::panic::set_hook` crash log (`~/.local/share/vega/crash.log`), background Git status propagation (files and parent directories), background thumbnail/preview loading with `catch_unwind`, and `pkexec` Polkit fallback on `PermissionDenied`.
- `src/core/config.rs` — Persistent `VegaSettings` (`~/.config/vega/settings.json`) and `PinnedPlace` (`~/.config/vega/pins.json`).
- `src/core/scanner.rs` — Streaming `scan_directory` (`rayon` + `flume`) and `sort_entries` respecting `folders_first`.
- `src/core/filter.rs` — `nucleo-matcher` fuzzy filter and extension filter.
- `src/core/git.rs` — `libgit2` (`git2`) repo discovery, branch name, and cached status map.
- `src/core/watcher.rs` — `notify` inotify directory watcher.
- `src/core/entry.rs`, `src/core/tags.rs` — `FileEntry`, `FileCategory`, `GitStatus`, and tags store.
- `src/ops/fileops.rs` — Hardened `copy_files` (atomic `.vega.tmp.<pid>` + `sync_all` + `rename`, self/descendant guard), `move_files` (strict `EXDEV` cross-device fallback), `delete_files_permanent` (refuses `/`, `.`, `..`), `trash_files`, `create_file` (`create_new(true)`), `create_directory`, `rename_entry`.
- `src/ops/archive.rs` — `ArchiveFormat` (`Zip`, `Rar`, `TarGz`, `TarZst`, `TarBz2`, `TarXz`), `list_contents`, `extract` (with `safe_join_within` ZIP Slip guard and 512 MB decompression-bomb cap), `compress`.
- `src/ops/history.rs` — `OperationHistory` (`UndoAction` Undo/Redo stack).
- `src/ops/queue.rs` — `OperationQueue` with priority, pause/cancel/retry, and JSON crash recovery (`Running` -> `Partial`).
- `src/ops/checksum.rs`, `src/ops/rename.rs` — BLAKE3/SHA-256/MD5 checksums and regex bulk rename.
- `src/core/state_store.rs` — `WorkspaceState` for bookmarks, tabs, history, and split-pane persistence.
- `src/utils/paths.rs`, `src/utils/human.rs`, `src/utils/i18n.rs` — `expand_tilde`, `collapse_home`, `safe_join_within`, human-readable sizes/dates, and `i18n` helpers.

## Desktop & Launcher Integration
- Desktop entry: `~/.local/share/applications/vega.desktop` -> `/home/baanbhaba/projects/project-vega/target/debug/vega`
- Polkit auto-mount rule for removable drives: `/etc/polkit-1/rules.d/10-udisks2.rules`

## Build & Test Commands
```bash
cd /home/baanbhaba/projects/project-vega
cargo build
cargo test
sudo ./scripts/run_root_fs_tests.sh   # Disposable loopback ext4/btrfs/vfat/exfat tests
```

## Stress-Testing Status (`tests.md`)
- Automated test suites:
  - `src/lib.rs` & `src/main.rs` unit tests (13)
  - `tests/stress_paths_and_ops.rs` (10, including `proptest`)
  - `tests/stress_fs_and_ops.rs` (4)
  - `tests/stress_archives_search_and_races.rs` (3)
  - `tests/stress_remaining_modules.rs` (6)
  - `tests/stress_fault_injection.rs` (4)
  - `tests/stress_endurance_and_security.rs` (3)
  - `tests/stress_desktop_and_tags.rs` (3)
  - `tests/stress_batch4.rs` (5)
  - `tests/stress_batch5.rs` (4)
  - `tests/stress_batch6.rs` (2)
  - `tests/stress_batch7.rs` (2)
  - `tests/stress_batch8.rs` (3)
  - `tests/stress_batch9.rs` (5)
  - `tests/stress_batch10.rs` (4)
  - `tests/stress_batch11.rs` (3)
  - `tests/stress_batch12.rs` (3)
  - `tests/stress_batch13.rs` (4)
  - `tests/stress_batch14.rs` (3)
  - `tests/stress_batch15.rs` (3)
  - `tests/stress_batch16.rs` (2)
  - `tests/stress_batch17.rs` (2, written alongside `SortBy::Permissions` / `SortBy::NameCaseSensitive` / `natural_cmp` in `src/core/scanner.rs`; stopped before test run completed)
- `tests.md` tracking: **484 `[x]`** verified items, **554 `[ ]`** remaining (kernel/network/hardware/multi-DE manual items and unbuilt UI features). Never tick `[x]` unless backed by a passing test.
- Background `continue` cron (`task-846`) cancelled per user request.
