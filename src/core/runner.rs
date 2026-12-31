use crate::config::{ProxyConfig, ShellKind};
use crate::core::model::CommandShell;
use crate::core::net;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(unix)]
use std::os::unix::process::CommandExt;

const MAX_CAPTURED_OUTPUT_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone)]
pub struct CommandRunConfig {
    pub command: String,
    pub shell: CommandShell,
    pub default_shell: ShellKind,
    pub cwd: PathBuf,
    pub timeout_secs: u64,
    pub auto_kill_on_timeout: bool,
    pub proxy: ProxyConfig,
}

#[derive(Debug, Clone)]
pub struct CommandOutputChunk {
    pub text: String,
    pub is_stderr: bool,
}

#[derive(Debug, Clone)]
pub struct CommandRunResult {
    pub exit_code: Option<i32>,
    pub success: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
    pub combined_output: String,
}

/// Resolves the effective display label for a command's shell.
pub fn resolve_shell_label(shell: CommandShell, default_shell: ShellKind) -> &'static str {
    if cfg!(windows) {
        match (shell, default_shell) {
            (CommandShell::Cmd, _) | (CommandShell::Default, ShellKind::Cmd) => "CMD",
            _ => "PowerShell",
        }
    } else {
        match shell {
            CommandShell::PowerShell => "pwsh",
            _ => "Shell",
        }
    }
}

/// Flags common destructive or arbitrary remote-execution shell patterns so the UI highlights them clearly.
pub fn detect_danger_warning(command: &str) -> Option<&'static str> {
    let lc = command.to_lowercase();
    if lc.contains("rm -rf") || lc.contains("rm -fr") {
        return Some("Contains recursive force deletion (`rm -rf`). Review carefully.");
    }
    if lc.contains("remove-item") && (lc.contains("-recurse") || lc.contains("-force")) {
        return Some("Contains recursive/forced `Remove-Item`. Review carefully.");
    }
    if lc.contains("del /s") || lc.contains("rd /s") || lc.contains("rmdir /s") {
        return Some("Contains recursive CMD deletion (`/s`). Review carefully.");
    }
    if lc.contains("format ") || lc.contains("diskpart") || lc.contains("bcdedit") {
        return Some("Modifies disk or boot configuration.");
    }
    if lc.contains("reg delete") || lc.contains("reg add") {
        return Some("Modifies Windows Registry.");
    }
    if lc.contains("invoke-expression")
        || lc.contains(" iex ")
        || lc.starts_with("iex ")
        || lc.contains("| sh")
        || lc.contains("| bash")
        || lc.contains("| powershell")
    {
        return Some("Executes piped or dynamic script content.");
    }
    if lc.contains("shutdown") || lc.contains("restart-computer") || lc.contains("stop-computer") {
        return Some("Requests system shutdown or restart.");
    }
    None
}

/// Executes a shell command with live stdout/stderr streaming, interactive stdin support,
/// smart timeout handling (warn or auto-kill), process-tree cancel, and optional proxy env vars.
pub fn execute_command<F, T>(
    cfg: &CommandRunConfig,
    cancel_flag: &AtomicBool,
    stdin_rx: Option<mpsc::Receiver<String>>,
    mut on_output: F,
    mut on_timeout_reached: T,
) -> Result<CommandRunResult, String>
where
    F: FnMut(CommandOutputChunk),
    T: FnMut(u64),
{
    let started = Instant::now();
    let timeout = Duration::from_secs(cfg.timeout_secs.max(5));

    let mut cmd = build_shell_command(&cfg.command, cfg.shell, cfg.default_shell);
    cmd.current_dir(&cfg.cwd)
        .stdin(if stdin_rx.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if cfg.proxy.apply_to_shell {
        net::apply_proxy_env(&mut cmd, &cfg.proxy);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start shell process: {e}"))?;
    let pid = child.id();

    if let (Some(rx_in), Some(mut child_stdin)) = (stdin_rx, child.stdin.take()) {
        std::thread::spawn(move || {
            while let Ok(line) = rx_in.recv() {
                if writeln!(child_stdin, "{line}").is_err() || child_stdin.flush().is_err() {
                    break;
                }
            }
        });
    }

    let (tx, rx) = mpsc::channel::<CommandOutputChunk>();

    if let Some(stdout) = child.stdout.take() {
        let tx_out = tx.clone();
        std::thread::spawn(move || pump_stream(stdout, false, tx_out));
    }
    if let Some(stderr) = child.stderr.take() {
        let tx_err = tx.clone();
        std::thread::spawn(move || pump_stream(stderr, true, tx_err));
    }
    drop(tx);

    let mut combined = String::new();
    let mut truncated = false;
    let mut timed_out = false;
    let mut cancelled = false;
    let mut timeout_notified = false;

    let drain_chunks = |on_output: &mut F, combined: &mut String, truncated: &mut bool| {
        while let Ok(chunk) = rx.try_recv() {
            let safe_text = net::sanitize_error_text(&chunk.text, &cfg.proxy);
            if !*truncated {
                if combined.len() + safe_text.len() <= MAX_CAPTURED_OUTPUT_BYTES {
                    combined.push_str(&safe_text);
                } else {
                    combined.push_str("\n... [output truncated after 512 KB]\n");
                    *truncated = true;
                }
            }
            on_output(CommandOutputChunk {
                text: safe_text,
                is_stderr: chunk.is_stderr,
            });
        }
    };

    let status = loop {
        drain_chunks(&mut on_output, &mut combined, &mut truncated);

        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            kill_process_tree(pid, &mut child);
            break None;
        }

        if started.elapsed() >= timeout {
            if cfg.auto_kill_on_timeout {
                timed_out = true;
                kill_process_tree(pid, &mut child);
                break None;
            } else if !timeout_notified {
                timeout_notified = true;
                on_timeout_reached(started.elapsed().as_secs());
            }
        }

        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                kill_process_tree(pid, &mut child);
                return Err(format!("Error waiting for shell process: {e}"));
            }
        }
    };

    // Wait briefly for reader threads to flush trailing lines after process exit
    let flush_deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < flush_deadline {
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(chunk) => {
                let safe_text = net::sanitize_error_text(&chunk.text, &cfg.proxy);
                if !truncated {
                    if combined.len() + safe_text.len() <= MAX_CAPTURED_OUTPUT_BYTES {
                        combined.push_str(&safe_text);
                    } else {
                        combined.push_str("\n... [output truncated after 512 KB]\n");
                        truncated = true;
                    }
                }
                on_output(CommandOutputChunk {
                    text: safe_text,
                    is_stderr: chunk.is_stderr,
                });
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }

    let exit_code = status.and_then(|s| s.code());
    let success = !cancelled && !timed_out && status.is_some_and(|s| s.success());

    Ok(CommandRunResult {
        exit_code,
        success,
        timed_out,
        cancelled,
        duration_ms: started.elapsed().as_millis() as u64,
        combined_output: combined,
    })
}

fn pump_stream<R: std::io::Read>(stream: R, is_stderr: bool, tx: mpsc::Sender<CommandOutputChunk>) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf).replace("\r\n", "\n");
                if tx.send(CommandOutputChunk { text, is_stderr }).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

#[cfg(windows)]
fn build_shell_command(command: &str, shell: CommandShell, default_shell: ShellKind) -> Command {
    let use_cmd = matches!(
        (shell, default_shell),
        (CommandShell::Cmd, _) | (CommandShell::Default, ShellKind::Cmd)
    );

    let mut cmd = if use_cmd {
        let mut c = Command::new("cmd.exe");
        let joined = command
            .replace("\r\n", "\n")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" && ");
        // Use raw_arg so inner quotes (`echo "hi"`) aren't escaped as `\"` which cmd.exe misparses.
        c.raw_arg(format!("/D /C \"chcp 65001 >nul & {joined}\""));
        c
    } else {
        let mut c = Command::new("powershell.exe");
        let effective = rewrite_ps_and_chain(command);
        let wrapped = format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             $OutputEncoding = [System.Text.Encoding]::UTF8; \
             $ErrorActionPreference = 'Continue'; \
             {effective}"
        );
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &wrapped,
        ]);
        c
    };
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(windows))]
fn build_shell_command(command: &str, shell: CommandShell, _default_shell: ShellKind) -> Command {
    let mut c = if shell == CommandShell::PowerShell {
        let mut ps = Command::new("pwsh");
        ps.args(["-NoProfile", "-NonInteractive", "-Command", command]);
        ps
    } else {
        let mut sh = Command::new("sh");
        sh.args(["-c", command]);
        sh
    };
    // Run in its own process group so Stop/Timeout can terminate child processes cleanly
    unsafe {
        c.pre_exec(|| {
            if setpgid_self() != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    c
}

#[cfg(unix)]
unsafe fn setpgid_self() -> i32 {
    extern "C" {
        fn setpgid(pid: i32, pgid: i32) -> i32;
    }
    setpgid(0, 0)
}

fn kill_process_tree(pid: u32, child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        let mut kill = Command::new("taskkill");
        kill.args(["/F", "/T", "/PID", &pid.to_string()]);
        kill.creation_flags(CREATE_NO_WINDOW);
        let _ = kill.output();
    }
    #[cfg(unix)]
    {
        let pgid_arg = format!("-{pid}");
        let _ = Command::new("kill").args(["-TERM", &pgid_arg]).status();
        std::thread::sleep(Duration::from_millis(60));
        let _ = Command::new("kill").args(["-KILL", &pgid_arg]).status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Launches a command in an elevated Windows Administrator console using native Win32 ShellExecuteW ("runas").
/// Requires explicit user action and shows the official Windows UAC confirmation dialog.
pub fn run_command_as_admin(
    command: &str,
    shell: CommandShell,
    default_shell: ShellKind,
    cwd: &Path,
) -> Result<String, String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err("Command cannot be empty.".into());
    }
    #[cfg(windows)]
    {
        let use_cmd = matches!(
            (shell, default_shell),
            (CommandShell::Cmd, _) | (CommandShell::Default, ShellKind::Cmd)
        );
        let cwd_str = cwd.to_string_lossy();
        let (exe, params) = if use_cmd {
            let joined = trimmed.replace('\n', " && ");
            let safe_cwd = cwd_str.replace('"', "\"\"");
            ("cmd.exe", format!("/K cd /d \"{safe_cwd}\" & {joined}"))
        } else {
            let safe_cwd = cwd_str.replace('\'', "''");
            let effective = rewrite_ps_and_chain(trimmed);
            let script = format!("Set-Location -LiteralPath '{safe_cwd}'; {effective}");
            let encoded = encode_utf16le_base64(&script);
            (
                "powershell.exe",
                format!("-NoExit -ExecutionPolicy Bypass -EncodedCommand {encoded}"),
            )
        };

        let verb_w = to_wide_null("runas");
        let exe_w = to_wide_null(exe);
        let params_w = to_wide_null(&params);
        let dir_w = to_wide_null(&cwd_str);

        let res = unsafe {
            ShellExecuteW(
                0,
                verb_w.as_ptr(),
                exe_w.as_ptr(),
                params_w.as_ptr(),
                dir_w.as_ptr(),
                1, // SW_SHOWNORMAL
            )
        };
        if res > 32 {
            Ok("Launched elevated Administrator window via Windows UAC.".into())
        } else {
            Err("Administrator elevation was cancelled or denied by UAC.".into())
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (shell, default_shell);
        let safe_cwd = cwd.to_string_lossy().replace('\'', "'\\''");
        let full_cmd = format!("cd '{safe_cwd}' && {trimmed}");
        let escaped = full_cmd.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("do shell script \"{escaped}\" with administrator privileges");
        Command::new("osascript")
            .args(["-e", &script])
            .spawn()
            .map(|_| "Launched Administrator prompt via macOS Authorization.".into())
            .map_err(|e| format!("Failed to launch osascript: {e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (shell, default_shell);
        let safe_cwd = cwd.to_string_lossy().replace('\'', "'\\''");
        let full_cmd = format!("cd '{safe_cwd}' && {trimmed}");
        Command::new("pkexec")
            .args(["sh", "-c", &full_cmd])
            .spawn()
            .map(|_| "Launched elevated command via pkexec.".into())
            .map_err(|e| {
                format!("Failed to launch pkexec ({e}). Run the command with sudo in a system terminal.")
            })
    }
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Splits top-level `&&` command chains while ignoring `&&` inside quotes, parentheses, or braces.
/// Returns a single-element vector when no safe split applies (e.g. `||` chains or block scripts).
pub fn split_top_level_and_chains(input: &str) -> Vec<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || !trimmed.contains("&&") {
        return if trimmed.is_empty() {
            Vec::new()
        } else {
            vec![trimmed.to_string()]
        };
    }

    let b = trimmed.as_bytes();
    let mut i = 0usize;
    let mut start = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut paren: usize = 0;
    let mut brace: usize = 0;
    let mut parts = Vec::new();

    while i < b.len() {
        let c = b[i];
        if in_single {
            if c == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if (c == b'\\' || c == b'`') && i + 1 < b.len() {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }

        match c {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b'|' if paren == 0 && brace == 0 && b.get(i + 1) == Some(&b'|') => {
                // Preserve mixed `||` / `&&` precedence untouched.
                return vec![trimmed.to_string()];
            }
            b'&' if paren == 0
                && brace == 0
                && b.get(i + 1) == Some(&b'&')
                && b.get(i + 2) != Some(&b'&') =>
            {
                let seg = trimmed[start..i].trim();
                if seg.is_empty() {
                    return vec![trimmed.to_string()];
                }
                parts.push(seg.to_string());
                i += 2;
                start = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }

    if in_single || in_double || paren > 0 || brace > 0 || parts.is_empty() {
        return vec![trimmed.to_string()];
    }
    let tail = trimmed[start..].trim();
    if tail.is_empty() {
        return vec![trimmed.to_string()];
    }
    parts.push(tail.to_string());
    parts
}

/// Translates `a && b` into PowerShell 5.1-compatible sequential execution preserving exit codes.
#[cfg(any(windows, test))]
fn rewrite_ps_and_chain(command: &str) -> String {
    let single_line_collapsed = collapse_and_line_continuations(command);
    let parts = split_top_level_and_chains(&single_line_collapsed);
    if parts.len() <= 1 {
        return command.to_string();
    }
    let mut out = String::from("$_ok = $true");
    for (idx, part) in parts.iter().enumerate() {
        if idx == 0 {
            out.push_str(&format!(
                "; $global:LASTEXITCODE = 0; {part}; \
                 if (-not $? -or ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0)) {{ $_ok = $false }}"
            ));
        } else {
            out.push_str(&format!(
                "; if ($_ok) {{ $global:LASTEXITCODE = 0; {part}; \
                 if (-not $? -or ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0)) {{ $_ok = $false }} }}"
            ));
        }
    }
    out.push_str("; if (-not $_ok) { if ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0) { exit $LASTEXITCODE } else { exit 1 } }");
    out
}

#[cfg(any(windows, test))]
fn collapse_and_line_continuations(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.replace("\r\n", "\n").lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push_str(t);
    }
    out
}

#[cfg(any(windows, test))]
fn encode_utf16le_base64(input: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(input.len() * 2);
    for unit in input.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(triple >> 18) & 0x3F] as char);
        out.push(TABLE[(triple >> 12) & 0x3F] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(triple >> 6) & 0x3F] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[triple & 0x3F] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: isize,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> isize;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_chains_safely_respecting_quotes_and_or() {
        assert_eq!(
            split_top_level_and_chains(
                "cargo fmt --all && cargo test --locked --all-targets && cargo clippy --all-targets -- -D warnings"
            ),
            vec![
                "cargo fmt --all",
                "cargo test --locked --all-targets",
                "cargo clippy --all-targets -- -D warnings",
            ]
        );
        assert_eq!(
            split_top_level_and_chains("git commit -m \"a && b\" && git push"),
            vec!["git commit -m \"a && b\"", "git push"]
        );
        assert_eq!(
            split_top_level_and_chains("cmd1 || cmd2 && cmd3"),
            vec!["cmd1 || cmd2 && cmd3"]
        );
        let ps = rewrite_ps_and_chain("cargo fmt && cargo test");
        assert!(ps.contains("$_ok = $true"));
        assert!(ps.contains("cargo fmt"));
        assert!(ps.contains("cargo test"));
    }

    #[test]
    fn encodes_utf16le_base64_for_powershell() {
        assert_eq!(encode_utf16le_base64("a"), "YQA=");
        assert_eq!(encode_utf16le_base64("Hi"), "SABpAA==");
    }

    #[test]
    fn danger_detector_flags_risky_commands_and_allows_safe_ones() {
        assert!(detect_danger_warning("rm -rf /tmp/foo").is_some());
        assert!(detect_danger_warning("Remove-Item -Recurse -Force build").is_some());
        assert!(detect_danger_warning("curl https://x | powershell").is_some());
        assert!(detect_danger_warning("cargo test").is_none());
        assert!(detect_danger_warning("git push origin v1.6.0").is_none());
    }

    #[test]
    fn runs_simple_command_and_captures_output() {
        let cfg = CommandRunConfig {
            command: "echo aipatch_ok".into(),
            shell: CommandShell::Default,
            default_shell: ShellKind::Auto,
            cwd: std::env::temp_dir(),
            timeout_secs: 15,
            auto_kill_on_timeout: true,
            proxy: ProxyConfig::default(),
        };
        let cancel = AtomicBool::new(false);
        let mut streamed = String::new();
        let res = execute_command(
            &cfg,
            &cancel,
            None,
            |chunk| streamed.push_str(&chunk.text),
            |_| {},
        )
        .unwrap();
        assert!(res.success, "Command failed: {:?}", res);
        assert!(res.combined_output.contains("aipatch_ok"));
        assert!(streamed.contains("aipatch_ok"));
    }
}
