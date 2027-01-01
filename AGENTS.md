# AGENTS.md — AiPatch

Guidance for AI coding agents working in `NetForgeDev/AiPatch` (cross-platform Windows / Linux / macOS Rust/egui utility implementing a minimal-token `@@` patch protocol).

## Commands
- Run all tests: `cargo test`
- Run dev GUI: `cargo run`
- Build portable release binary (`target/release/AiPatch.exe`): `cargo build --release`
- Release tagging (SemVer — `1.x.0` features, `1.x.y` bugfixes): update `Cargo.toml`, run `cargo test`, commit, push, then `git tag -a vX.Y.Z -m "..." && git push origin vX.Y.Z` (triggers `.github/workflows/release.yml`).

## Module Map
- `src/main.rs` — Entry point (`centered: true`, dynamic min size baseline, custom icon, startup `.old` exe cleanup, and `Local\NetForgeDev_AiPatch_Instance` mutex for installer running-instance detection).
- `src/config.rs` — `AppConfig`, `ProjectProfile` (`{data_dir}/projects/<hash>.json`), `ProxyConfig` (global), `ShellKind`, `PromptSplitMode` + `build_prompt_from_config` / `effective_prompt()` (Prompt Builder toggles & extra note), `StorageLocation` (`PortableNextToExe` / `SystemAppData` / `CustomFolder` + `pointer.json` bootstrap), installed-mode detection (`.installed` / `is_exe_dir_writable` / `default_for_environment`), safe 2-phase `migrate_storage`, `reset_all_storage`.
- `src/prompt.rs` & `PROMPT.md` — Canonical Magic System Prompt (`src/prompt.rs` embeds `PROMPT.md` via `include_str!("../PROMPT.md")`).
- `src/updater.rs` — Cross-platform GitHub Releases self-updater with SHA-256 verification and full SemVer 2.0 pre-release channel support (`include_prereleases`, auto-tracking preview -> stable on pre-release builds; `.github/workflows/release.yml` sets `prerelease: true` & `make_latest: false` for tags containing `-`) + `PROMPT.md` updater (routed through `core::net`).
- `installer/AiPatch.iss` — Inno Setup 6 Windows Installer script (Per-User default with optional All-Users dialog, `.installed` marker, `AppMutex`, and `/relaunch=1` support; built alongside Windows Portable, Linux, and macOS artifacts in `.github/workflows/release.yml`).
- `src/icon.rs` & `build.rs` — Procedural 4×4 supersampled `< ✦ >` Fluent icon + Windows PE resource embedding.
- `src/core/net.rs` — Global proxy engine (`Direct` / `System` / `Custom` for HTTP/HTTPS/SOCKS4/SOCKS5/SOCKS5h), `ureq` agent factory, tool env propagation, credential sanitization, and connectivity tester.
- `src/core/model.rs` — `PatchOp` (`NewFile`, `EditFile`, `Delete`, `Move`, `Copy`, `Download`, `RunCommand`, `Archive`, `Extract`, `PackRequest`), `PackRequestItem`, `CommandShell`, and `EditTarget` (`Find`, `InsertAfter`, `InsertBefore`, `Sub`, `Regex`, `Dedup`, `Sort`, `Trim`, `Wrap`, `Format`, `Case`, `LineRange`).
- `src/core/parser.rs` & `src/core/parser_ser.rs` — Fault-tolerant `@@` parser (supports `@@GET`, `@@RUN`, `@@ZIP`, `@@UNZIP`, `@@PACK`, case-insensitive directive keywords, auto-closing on missing `@@END`, separator tolerance, nested Markdown fence guard, typo suggestions, compact `build_parse_error_report` excerpts, inner `@@END` recovery, `\@@` escaping including `@@FROM`, Anti-Lazy AI guard) and lossless `serialize_patch`.
- `src/core/archive.rs` — Shared Pure-Rust `.zip` (including AES/ZipCrypto encrypted ZIP password verification) & `.tar.gz`/`.tgz` compressor/extractor guarded against Zip Slip and Zip Bombs.
- `src/core/downloader.rs` — Streaming HTTP/HTTPS downloader with `TransferControl` (Pause/Resume/Cancel + Range resume), interactive oversize confirmation hook, and `archive::extract_archive_safe` delegation.
- `src/core/runner.rs` — Non-blocking PowerShell/CMD runner (`CREATE_NO_WINDOW`, UTF-8, live stdout/stderr streaming, interactive `stdin` pipe, non-destructive timeout alert or opt-in auto-kill, process-tree `taskkill`, danger-pattern detector, and manual Win32 `ShellExecuteW("runas")` UAC launcher).
- `src/core/sha256.rs` — Pure-Rust streaming SHA-256 (FIPS 180-4) verifying downloaded release binaries against `SHA256SUMS.txt` in `src/updater.rs`.
- `src/core/applier.rs`, `src/core/applier_vfs.rs`, `src/core/applier_match.rs` & `src/core/applier_fix.rs` — Dry-run `build_plan`, streaming `apply_plan_with_callbacks` (per-op `ApplyReport` & atomic writes), `reapply_snapshot_with_password`, symlink-safe sandbox & `VirtualFs` (`applier_vfs`), pure in-memory matching (`applier_match`: exact/fuzzy/token-normalized `@@FIND`, single-pass multi-block error reporting, delimiter balance warnings), and Fix Mode merging/error context (`applier_fix`: `@@PACK`-safe merging, non-edit op error formatting).
- `src/core/backup.rs` — Project-scoped snapshots & Undo under `{data_dir}/backups/` using lightweight `manifest.json` index + lazy `details.json` (`ensure_snapshot_details`) and path-canonicalization caching for instant async History loading.
- `src/core/diff.rs` — Pure-Rust Myers diff engine (with common prefix/suffix trimming and bounded fallback for massive rewrites) powering multi-hunk Diff Previews.
- `src/core/packer.rs` — Background project scanner, tree builder, advanced filter (`matches_pack_filter` (multi-file `,`/`;`/`|` lists & exclusions), `pack_requested_context`), multi-language `Outline Only` extractor.
- `src/core/git.rs` — Universal Git repo cloner (hidden console `CREATE_NO_WINDOW`, flag-injection guard, global proxy integration).
- `src/core/transforms.rs` — Pure-Rust text transformation engine powering bulk `@@` protocol directives (`@@REGEX`/ `@@REGEX*`, `@@DEDUP`, `@@SORT`, `@@TRIM`, `@@WRAP`, `@@FMT`, `@@CASE`).
- `src/ui/ansi.rs` — Terminal ANSI CSI parser, span color mapping, and plain-line error/warning/milestone classifier.
- `src/ui/win32_focus.rs` — Native Windows `SetForegroundWindow` focus (never synthetic `VK_MENU`) + `FlashWindowEx` / Unix `RequestUserAttention`.
- `src/ui/dialogs.rs` — Recent Projects popover, Clone Git Repository dialog, and interactive oversize-download / encrypted-ZIP modals.
- `src/ui/shell_helpers.rs` — Cross-platform folder opener, dynamic min window sizing, pasted `@@RUN` stripper, command splitter, and exit formatter.
- `src/ui/theme/{mod,palette,layout,widgets,text_menu}.rs` — Modular Fluent Design 2 theme system: 9 surface palettes & 7 accents (`palette`), overflow-safe `fluent_action_banner` / `responsive_tab_header` / `fluent_modal` (`layout`), atomic `checkbox_impl` / `action_chip` / `removable_chip` / `compact_button` / `numeric_text_edit` / `op_tag` (`widgets`), and retry-safe `attach_text_context_menu` (`text_menu`).
- `src/ui/app.rs` — Core `AiPatchApp` state, clipboard watcher (with Zero-Click `@@RUN` safety pause), background worker channel, sidebar, top bar, Recent Projects popover, Clone dialog, floating toast.
- `src/ui/*_tab.rs` — Modular tabs: `patch_tab`, `pack_tab`, `prompt_tab`, `terminal_tab`, `history_tab`, `settings_tab`, `about_tab`.

## Critical Invariants & Gotchas
- **License & Brand:** `GPL-3.0-only` + `NOTICE`. Never change license to MIT or reuse `AiPatch` name/logo on forks.
- **Zero-prerequisite portable `.exe`:** `.cargo/config.toml` sets `+crt-static` on `x86_64-pc-windows-msvc`. Keep dependencies pure Rust and minimal (no Electron, WebView2, `libgit2`, or `.bat` scripts).
- **Windows Focus Bug Prevention:** Always use `src/ui/win32_focus.rs`—**NEVER** call `ViewportCommand::Focus` on Windows (winit injects a synthetic `VK_MENU` / Right Alt keypress that triggers global hotkeys like Mumble mute).
- **Storage Safety:** Never call `remove_dir_all` on user-selected storage directories; only remove AiPatch-owned items (`config.json`, `backups/`, `projects/`). Always normalize paths via `normalize_project_key` (resolves Windows 8.3 short paths like `RUNNER~1`).
- **Config Compatibility:** Keep `#[serde(default)]` on `AppConfig` and `ProjectProfile`.
- **egui 0.33 Rules:** Use explicit `1.0_f32` in `Stroke::new`, `i8` for `Margin`, `u8` for `CornerRadius`, atomic `allocate_exact_size` widgets inside `horizontal_wrapped`, and `ui.push_id` inside dynamic card loops.
- **Patch Execution Safety:** Never run disk I/O or network/process calls (`apply_plan_with_callbacks`, `scan_project_files`, `clone_repository`, `test_proxy_connection`, History load/inspect/restore/reapply/delete, `Undo Last`, `execute_command`) on the UI thread; keep `apply_plan_with_callbacks` strictly sequential on its background worker thread; block `@@RUN` patch execution while `terminal_running` is true; keep `resolve_safe_path` rejecting symlinks escaping `project_root`.
- **Shell & Download Safety:** `allow_shell_commands` and `auto_kill_on_timeout` default to `false`; patches containing `@@RUN` must NEVER auto-apply in Zero-Click mode; UAC elevation (`run_command_as_admin`) is manual-only via Terminal button (never callable from AI patches); `@@GET` only allows `http://`/`https://`, asks confirmation when exceeding `max_download_mb`, and enforces `resolve_safe_path` + Zip Slip/Zip Bomb limits; always sanitize proxy passwords via `net::sanitize_error_text`.
- **Responsive Window Minimum:** Dynamically update `ViewportCommand::MinInnerSize` proportionally to `ui_scale` (`apply_dynamic_min_window_size`) so layout never clips at any zoom level (85%–135%).
- **Release Asset Naming Compatibility:** Windows assets are named `AiPatch-Windows-x64-Portable.exe` and `AiPatch-Windows-x64-Setup.exe` (`P` before `S` alphabetically, preserving compatibility with `<= v1.9.0` updaters), alongside `AiPatch-Linux-x64.tar.gz`, `AiPatch-macOS-arm64.tar.gz`, and `AiPatch-macOS-x64.tar.gz`.
- **Responsive Overflow-Safe Banners:** Always use `theme::fluent_action_banner` (never ad-hoc `ui.horizontal` with unwrapped `ui.label` + `right_to_left` buttons) and add `.wrap()` on dynamic error/warning labels inside cards so long paths never push buttons off-screen or widen `CentralPanel`.

## Boundaries
- **Always:** Run `cargo test` and `cargo clippy --all-targets` with 0 warnings; edit `PROMPT.md` directly (embedded at compile time in `src/prompt.rs`); wrap `@@...` tokens in backticks (e.g. `` `@@RUN` ``) in Git commit/tag messages so GitHub never parses them as `@user` mentions (`.github/workflows/release.yml` also auto-protects Release Notes); update `AGENTS.md` whenever modules, commands, or invariants change.
- **Never:** Introduce silent edit dropping in `parser.rs`, weaken `resolve_safe_path` sandboxing, or add heavy native C/JS runtimes.