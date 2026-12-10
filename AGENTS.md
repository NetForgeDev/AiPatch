# AGENTS.md — AiPatch

Guidance for AI coding agents working in `NetForgeDev/AiPatch` (portable Windows x64 Rust/egui utility implementing a minimal-token `@@` patch protocol).

## Commands
- Run all tests: `cargo test`
- Run dev GUI: `cargo run`
- Build portable release binary (`target/release/AiPatch.exe`): `cargo build --release`
- Release tagging (SemVer — `1.x.0` features, `1.x.y` bugfixes): update `Cargo.toml`, run `cargo test`, commit, push, then `git tag -a vX.Y.Z -m "..." && git push origin vX.Y.Z` (triggers `.github/workflows/release.yml`).

## Module Map
- `src/main.rs` — Entry point (`centered: true`, custom icon, startup `.old` exe cleanup).
- `src/config.rs` — `AppConfig`, `ProjectProfile` (`{data_dir}/projects/<hash>.json`), `ProxyConfig` (global), `ShellKind`, `StorageLocation` (`PortableNextToExe` / `SystemAppData` / `CustomFolder` + `pointer.json` bootstrap), safe 2-phase `migrate_storage`, `reset_all_storage`.
- `src/prompt.rs` & `PROMPT.md` — Canonical Magic System Prompt (**always keep both files strictly in sync**).
- `src/updater.rs` — GitHub Releases self-updater (zero-`.bat` in-place `.exe` rename-swap) + `PROMPT.md` updater (routed through `core::net`).
- `src/icon.rs` & `build.rs` — Procedural 4×4 supersampled `< ✦ >` Fluent icon + Windows PE resource embedding.
- `src/core/net.rs` — Global proxy engine (`Direct` / `System` / `Custom` for HTTP/HTTPS/SOCKS4/SOCKS5/SOCKS5h), `ureq` agent factory, tool env propagation, credential sanitization, and connectivity tester.
- `src/core/model.rs` — `PatchOp` (`NewFile`, `EditFile`, `Delete`, `Move`, `Copy`, `Download`, `RunCommand`), `CommandShell`, and `EditTarget` (`Find`, `InsertAfter`, `InsertBefore`, `Sub`, `Regex`, `Dedup`, `Sort`, `Trim`, `Wrap`, `Format`, `Case`, `LineRange`).
- `src/core/parser.rs` — Fault-tolerant `@@` parser (supports `@@GET`, `@@RUN`, inner `@@END` recovery, `\@@` escaping, Anti-Lazy AI guard, and lossless `serialize_patch`).
- `src/core/downloader.rs` — Streaming HTTP/HTTPS downloader with `TransferControl` (Pause/Resume/Cancel + Range resume) and Pure-Rust `.zip`/`.tar.gz`/`.tgz` extraction guarded against Zip Slip and Zip Bombs.
- `src/core/runner.rs` — Non-blocking PowerShell/CMD runner (`CREATE_NO_WINDOW`, UTF-8, live stdout/stderr streaming, timeout, process-tree `taskkill`, danger-pattern detector).
- `src/core/applier.rs` — Dry-run `build_plan` with `virtual_files` overlay, fuzzy fallback, `@@FROM` expansion, streaming `apply_plan_with_callbacks`, `plan_has_shell_commands`, `reapply_snapshot`, `build_smart_error_context`, `merge_fixes_into_document`, `split_document_by_exclusions`.
- `src/core/backup.rs` — Project-scoped snapshots & Undo under `{data_dir}/backups/` (including `append_paths_to_snapshot` for archive extracts and `has_shell_commands` tracking).
- `src/core/packer.rs` — Background project scanner, tree builder, advanced filter (`matches_pack_filter`), multi-language `Outline Only` extractor.
- `src/core/git.rs` — Universal Git repo cloner (hidden console `CREATE_NO_WINDOW`, flag-injection guard, global proxy integration).
- `src/core/transforms.rs` — Pure-Rust text transformation engine powering bulk `@@` protocol directives (`@@REGEX`/ `@@REGEX*`, `@@DEDUP`, `@@SORT`, `@@TRIM`, `@@WRAP`, `@@FMT`, `@@CASE`).
- `src/ui/theme.rs` — Windows 11 Fluent Design 2 Dark/Light palette (7 accents), custom checkboxes/toggles/sliders/icons, right-click `attach_text_context_menu`.
- `src/ui/app.rs` — Core `AiPatchApp` state, clipboard watcher (with Zero-Click `@@RUN` safety pause), background worker channel, native `win32_focus`, sidebar, top bar, Recent Projects popover, Clone dialog, floating toast.
- `src/ui/*_tab.rs` — Modular tabs: `patch_tab`, `pack_tab`, `prompt_tab`, `terminal_tab`, `history_tab`, `settings_tab`, `about_tab`.

## Critical Invariants & Gotchas
- **License & Brand:** `GPL-3.0-only` + `NOTICE`. Never change license to MIT or reuse `AiPatch` name/logo on forks.
- **Zero-prerequisite portable `.exe`:** `.cargo/config.toml` sets `+crt-static` on `x86_64-pc-windows-msvc`. Keep dependencies pure Rust and minimal (no Electron, WebView2, `libgit2`, or `.bat` scripts).
- **Windows Focus Bug Prevention:** Always use `win32_focus` in `src/ui/app.rs`—**NEVER** call `ViewportCommand::Focus` on Windows (winit injects a synthetic `VK_MENU` / Right Alt keypress that triggers global hotkeys like Mumble mute).
- **Storage Safety:** Never call `remove_dir_all` on user-selected storage directories; only remove AiPatch-owned items (`config.json`, `backups/`, `projects/`). Always normalize paths via `normalize_project_key` (resolves Windows 8.3 short paths like `RUNNER~1`).
- **Config Compatibility:** Keep `#[serde(default)]` on `AppConfig` and `ProjectProfile`.
- **egui 0.33 Rules:** Use explicit `1.0_f32` in `Stroke::new`, `i8` for `Margin`, `u8` for `CornerRadius`, atomic `allocate_exact_size` widgets inside `horizontal_wrapped`, and `ui.push_id` inside dynamic card loops.
- **Patch Execution Safety:** Never run disk I/O or network/process calls (`apply_plan_with_callbacks`, `scan_project_files`, `clone_repository`, `test_proxy_connection`, History restore/reapply/delete, `execute_command`) on the UI thread; keep `apply_plan_with_callbacks` strictly sequential on its background worker thread.
- **Shell & Download Safety:** `allow_shell_commands` defaults to `false`; patches containing `@@RUN` must NEVER auto-apply in Zero-Click mode; `@@GET` only allows `http://`/`https://` and enforces `resolve_safe_path` + Zip Slip/Zip Bomb limits; always sanitize proxy passwords via `net::sanitize_error_text` before displaying or logging errors.

## Boundaries
- **Always:** Run `cargo test` with 0 warnings; keep `src/prompt.rs` and `PROMPT.md` identical; update `AGENTS.md` whenever modules, commands, or invariants change.
- **Never:** Introduce silent edit dropping in `parser.rs`, weaken `resolve_safe_path` sandboxing, or add heavy native C/JS runtimes.