# AiPatch Architecture Guide (AI Context Cheat Sheet)

Portable Windows x64 Rust (`eframe` / `egui`) GUI utility implementing a token-minimal `@@` patch protocol for web AI chats.

## Module Map
- `src/main.rs` — Window entry point (`centered: true`, native icon, startup `.old` cleanup).
- `src/config.rs` — `AppConfig` (global) & `ProjectProfile` (per-project overrides stored in `{data_dir}/projects/<hash>.json`).
- `src/prompt.rs` — Built-in `MAGIC_PROMPT` (kept in sync with root `PROMPT.md`).
- `src/updater.rs` — GitHub Releases self-updater (zero-`.bat` in-place `.exe` swap via rename-while-running) + `PROMPT.md` updater.
- `src/icon.rs` — Procedural 4x4 supersampled Fluent `< ✦ >` RGBA icon generator.
- `src/core/model.rs` — `PatchOp` (`NewFile`, `EditFile`, `Delete`, `Move`, `Copy`), `EditTarget` (`Find`, `InsertAfter`, `InsertBefore`, `Sub`, `LineRange`).
- `src/core/parser.rs` — Fault-tolerant parser (`@@NEW`, `@@EDIT`, `@@FIND`/`@@...`, `@@AFTER`, `@@BEFORE`, `@@SUB`/`@@SUB*` with `@@>`, `@@LINE`, `@@CPY`, `@@DEL`, `@@MOV`, `\@@` unescaping, Anti-Lazy AI guard).
- `src/core/applier.rs` — Dry-run `build_plan` with `virtual_files` overlay (stacks multi-op edits on the same file), fuzzy fallback, `@@FROM` expansion, `reapply_snapshot`, and `build_smart_error_context`.
- `src/core/backup.rs` — Project-scoped snapshot creation, restore, and manifest updates under `{data_dir}/backups/`.
- `src/core/git.rs` — Universal Git repository cloning (GitHub/GitLab/Bitbucket/SSH/HTTPS, hidden console on Windows, Git presence check).
- `src/core/packer.rs` — Background project scanner, tree builder (`build_project_tree`), advanced filter (`matches_pack_filter`), `Outline Only` signature extractor, and context exporter.
- `src/ui/theme.rs` — Windows 11 Fluent Design 2 palette (Dark/Light + 7 accents), native fonts, custom checkboxes/toggles/sliders/icons.
- `src/ui/app.rs` — Core `AiPatchApp` state, clipboard watcher, native Win32 foreground focus (no `Alt` key injection), background task loop, sidebar, top bar + Recent Projects popover, floating toast.
- `src/ui/*_tab.rs` — Modular UI views (`patch_tab`, `pack_tab`, `prompt_tab`, `history_tab`, `settings_tab`, `about_tab`).
- `LICENSE` & `NOTICE` — Licensed under `GPL-3.0-only` (Copyright © 2026 NetForgeDev); `AiPatch` name & `< ✦ >` logo are reserved for official releases.

## Key Design Invariants
1. **Pure Rust, single portable `.exe`:** No Electron/WebView2, no `.bat` scripts, `#[serde(default)]` on config structs, `GPL-3.0-only` license.
2. **Safety sandbox:** All patch paths pass `resolve_safe_path`; `build_plan` validates in-memory before touching disk.
3. **Responsive egui UI:** Every tab adapts below ~680px width; lists use virtualized `ScrollArea::show_rows`.
4. **No fake Alt keypresses on Windows:** Always use `win32_focus` instead of `ViewportCommand::Focus` so global hotkeys (e.g. Mumble Right Alt) are never triggered.