<div align="center">

<img src="assets/logo.svg" alt="AiPatch Logo" width="112" height="112" />

# AiPatch

**Ultra-Lightweight Portable AI Code Patcher — Save up to 75–90% of Your AI Tokens**

[![Latest Release](https://img.shields.io/github/v/release/NetForgeDev/AiPatch?style=flat-square&color=38bdf8)](https://github.com/NetForgeDev/AiPatch/releases/latest)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-0078d4?style=flat-square)](https://github.com/NetForgeDev/AiPatch/releases)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square)](https://www.rust-lang.org/)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-34d399?style=flat-square)](LICENSE)
[![CI](https://github.com/NetForgeDev/AiPatch/actions/workflows/ci.yml/badge.svg)](https://github.com/NetForgeDev/AiPatch/actions/workflows/ci.yml)

*Drop a single portable `.exe` into any project folder, paste one short prompt into ChatGPT, Claude, Gemini, or DeepSeek, and apply multi-file edits automatically — without ever regenerating whole files.*

[Download Latest Release](https://github.com/NetForgeDev/AiPatch/releases/latest) · [Magic System Prompt](PROMPT.md) · [Report Bug](https://github.com/NetForgeDev/AiPatch/issues)

</div>

---

## Preview

<div align="center">
  <img src="assets/screenshot.png" alt="AiPatch Windows 11 Fluent UI" width="880" />
</div>

---

## Why AiPatch?

When coding with web AI chats (ChatGPT, Claude, Gemini, DeepSeek), the biggest waste of tokens and message limits is asking the AI to rewrite an entire 400-line file just to change a single function — or manually copy-pasting scattered edits across multiple files.

**AiPatch** solves both problems with a **minimal-token patch protocol** and a **native Windows 11 Fluent Rust app** (~20 MB RAM, single portable binary, zero installation).

### Token Savings Comparison
*(Replacing a 100-line function inside a 400-line file)*

| Method | Search / Context Output | New Code Output | Total Output Tokens |
| :--- | :---: | :---: | :---: |
| Full-file rewrite | ~3,000 | ~1,000 | **~4,000 tokens** |
| Standard Search/Replace | ~1,000 | ~1,000 | **~2,000 tokens** |
| **AiPatch (`@@...` Wildcard Anchor)** | **~20** | ~1,000 | **~1,020 tokens** |
| **AiPatch (`@@LINE` with Context Pack)** | **~5** | ~1,000 | **~1,005 tokens** |

---

## Key Features

- **100% Language & File-Format Agnostic:** Works with Rust, Python, JavaScript/TypeScript, C++, Go, HTML/CSS, JSON, SQL, Markdown, and any text file.
- **Cross-Platform (Windows, Linux & macOS):** Choose **`AiPatch-Windows-x64-Setup.exe`** (Windows Installer), **`AiPatch-Windows-x64-Portable.exe`** (single zero-install binary), **`AiPatch-Linux-x64.tar.gz`**, or **`AiPatch-macOS-arm64/x64.tar.gz`** — zero Electron or WebView2 bloat.
- **Smart Clipboard Auto-Watch:** Automatically detects valid `@@` patch blocks the instant you hit Copy in your browser (with optional **Zero-Click Auto-Apply** mode).
- **Selective Patch Applier & AI Error Recovery:** Search or filter with **`Errors Only`**, include/skip individual changes, inspect **pure-Rust Myers** multi-hunk colored diffs, auto-save replaced unapplied patches in the **Patch Queue**, report **all failed blocks inside a file in one pass**, edit in a syntax-highlighted **Raw Editor**, or click **`Copy Error for AI`** / **`Copy File & Error for AI`** for instant Fix Mode merging.
- **Zero-Repeat Large Edits:** Supports `@@...` start/end anchor wildcards, bottom-to-top `@@LINE` edits, and literal `\@@` escaping so the AI never wastes tokens repeating old code.
- **Zero-Token Bulk Text Transform Directives:** Let AI run professional text operations directly inside `@@EDIT` without regenerating lines — **`@@REGEX` / `@@REGEX*`** (`$1/$2` groups), **`@@DEDUP`**, **`@@SORT`** (`asc|desc|num|len|rev`), **`@@TRIM`** (`both|empty`), **`@@WRAP`** (prefix/suffix), **`@@FMT`** (`json|json-min|lf|crlf`), and **`@@CASE`** (`upper|lower|title|snake|camel|pascal`), all with live Diff Preview and Undo.
- **Safe Downloads & Local Archiving (`@@GET`, `@@ZIP`, `@@UNZIP`):** Download files or compress/extract `.zip` and `.tar.gz`/`.tgz` archives inside the project sandbox with live progress, **Pause / Resume / Cancel**, interactive confirmation when a file exceeds your size limit, **password-protected ZIP** prompt, Zip Slip & Zip Bomb protection, and accurate Undo backups.
- **Built-in Terminal & Opt-in Shell Runner (`@@RUN`):** Dedicated **Terminal** tab with live streaming stdout/stderr, interactive **`stdin`** input for running processes, non-destructive long-running **Timeout** alerts (**Stop Process** / **Keep Waiting**), optional manual **Run as Admin (UAC)**, dangerous-command highlighting, `↑`/`↓` command history, standard ANSI terminal colors, drag-selection autoscroll, **Expand Log** mode, responsive header, right-click selection copy, **smart auto-scroll** (pauses instantly when you scroll up, with `Jump ↓`), 1-click **`Copy Last Error` / `Copy Last Run`** (saves tokens instead of copying the whole log), and a strict Zero-Click safety guard (with a quick `Allow @@RUN` toggle right inside the Terminal tab).
- **Global Proxy Support (`HTTP` / `HTTPS` / `SOCKS4` / `SOCKS5` / `SOCKS5h`):** Configure a single global proxy (or System/Direct) with built-in **Test Connection** — seamlessly applied across App Updates, Prompt Updates, Git Clone, `@@GET` downloads, and (optionally) `@@RUN` / Terminal commands.
- **Smart Context Packer:** Collapsible folder tree with **1-click tri-state folder selection**, saved per-project **Presets**, per-row 1-click exclude icons, compact **Pack Rules** panel, advanced filter syntax (`*.ts`, `.rs$`, `^src/`, `!exclude`, `a,b` OR), **Outline Only** mode (~85–95% fewer tokens), project directory tree export, compact line numbers (`1| code...`), **multi-file filter lists** (`main.rs, config.rs`, `;`, `|`, or pasted lines), **`@@PACK`** read-only AI context requests (with line clamping), and **Save as `.txt`** for large contexts.
- **Reversible History & Batch Undo / Re-apply:** Path-traversal sandbox, self-executable protection, Anti-Lazy AI guard, CRLF/LF preservation, smart fuzzy fallback, **Side-by-Side Before/After Inspector**, and chronological **Restore & Re-apply** (single or batch) with confirmation dialogs.
- **Windows 11 Fluent Design 2:** Dark & Light themes, 7 customizable accent colors, responsive layout across window sizes, smooth UI scaling, native `Segoe UI` & `Cascadia Mono` typography, `Always on Top`, and **taskbar/dock flash alerts** when background operations complete or need attention.
- **SHA-256 Verified Self-Updater & Prompt Builder:** Silently checks GitHub Releases, verifies downloads against `SHA256SUMS.txt` (pure-Rust SHA-256) before swapping in place, tracks **offline Token Savings** locally, supports **`Ctrl+1..7`** / **`Ctrl+Enter`** shortcuts, lets you pin **Terminal Favorites**, and configures full **Prompt Builder** controls or updates `PROMPT.md` independently.

---

## Quick Start (3 Steps)

1. **Download & Run:** Grab the build for your OS (**`AiPatch-Windows-x64-Setup.exe`**, **`AiPatch-Windows-x64-Portable.exe`**, **`AiPatch-Linux-x64.tar.gz`**, or **`AiPatch-macOS-arm64.tar.gz`**) from the [Latest Release](https://github.com/NetForgeDev/AiPatch/releases/latest) and launch AiPatch.
2. **Send the Magic Prompt once:** Click **`Copy Magic Prompt`** in the top bar and paste it into any AI chat (ChatGPT, Claude, Gemini, DeepSeek). After the AI replies `Ready.`, you can chat with it in **any language**.
3. **Copy & Apply:** Ask the AI to create, edit, move, or delete files. Hit **Copy** on the AI's code block — AiPatch detects it automatically, shows a colored Diff preview, and applies all changes across your project with full Undo protection.

---

## The `@@` Patch Protocol

Every directive uses minimal tokens with zero JSON escaping and works inside a single copyable fenced code block:

````text
@@NEW src/utils.py
def add(a, b):
    return a + b
@@END

@@EDIT src/app.py
@@FIND
fn old_function() {
@@...
    return result;
}
@@WITH
fn old_function() {
    return fast_result();
}
@@END

@@DEL src/legacy.txt
@@MOV docs/draft.md -> docs/guide.md
````

> See the full ready-to-paste system prompt in [`PROMPT.md`](PROMPT.md).

---

## System Requirements

- **Windows:** Windows 10 / Windows 11 (64-bit x64; zero runtime prerequisites — `VCRUNTIME140` is statically linked).
- **Linux:** 64-bit x64 with GTK3 (`libgtk-3-0`) and OpenGL / X11 or Wayland desktop libraries.
- **macOS:** macOS 11+ (Apple Silicon `arm64` & Intel `x64`). *(Unsigned builds may require right-click -> Open or `xattr -cr AiPatch` on first launch.)*
- **Optional:** `Git` in `PATH` is only needed if you use the built-in **Clone Repo...** dialog.

---

## Verify Release Checksum

Every GitHub Release is automatically built via GitHub Actions and includes `SHA256SUMS.txt`. To verify your download on Windows PowerShell:

```powershell
Get-FileHash .\AiPatch-Windows-x64-Setup.exe -Algorithm SHA256
Get-FileHash .\AiPatch-Windows-x64-Portable.exe -Algorithm SHA256
```

---

## Build from Source

Requires [Rust](https://rustup.rs/) (stable toolchain):

```bash
git clone https://github.com/NetForgeDev/AiPatch.git
cd AiPatch
cargo test
cargo build --release
```

The standalone binary will be generated at `target/release/AiPatch.exe` on Windows (or `target/release/AiPatch` on Linux/macOS).

---

## License & Brand Notice

**AiPatch** is licensed under the **[GNU General Public License v3.0 (GPL-3.0)](LICENSE)** — Copyright © 2026 **NetForgeDev**.

- You may freely inspect, use, and study the source code.
- Any modified or redistributed version must retain copyright attribution and be released under the same **GPL-3.0** license with full source code.
- The **AiPatch** name and `< ✦ >` logo are reserved for official releases by **NetForgeDev** (see [`NOTICE`](NOTICE)).