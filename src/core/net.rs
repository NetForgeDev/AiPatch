use crate::config::{ProxyConfig, ProxyMode};
use crate::updater::APP_VERSION;
use std::process::Command;
use std::time::{Duration, Instant};

/// Builds a `ureq::Agent` configured with the active global proxy and a global timeout.
pub fn build_http_agent(proxy: &ProxyConfig, timeout_secs: u64) -> Result<ureq::Agent, String> {
    let mut builder = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .timeout_connect(Some(Duration::from_secs(timeout_secs.min(15))));

    builder = apply_ureq_proxy(builder, proxy)?;
    Ok(builder.build().into())
}

/// Builds a `ureq::Agent` tailored for long/pausable file downloads (no short global cutoff).
pub fn build_download_agent(
    proxy: &ProxyConfig,
    connect_timeout_secs: u64,
) -> Result<ureq::Agent, String> {
    let mut builder = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(connect_timeout_secs)))
        .timeout_recv_response(Some(Duration::from_secs(connect_timeout_secs.max(30))))
        // Per-read timeout unblocks stalled streams for Cancel without cutting long active downloads.
        .timeout_per_read(Some(Duration::from_secs(connect_timeout_secs.max(20))));

    builder = apply_ureq_proxy(builder, proxy)?;
    Ok(builder.build().into())
}

fn apply_ureq_proxy(
    builder: ureq::config::ConfigBuilder<ureq::typestate::AgentScope>,
    proxy: &ProxyConfig,
) -> Result<ureq::config::ConfigBuilder<ureq::typestate::AgentScope>, String> {
    match proxy.mode {
        ProxyMode::Direct => Ok(builder.proxy(None)),
        ProxyMode::System => Ok(builder.proxy(ureq::Proxy::try_from_env())),
        ProxyMode::Custom => {
            let url = build_custom_proxy_url(proxy)?;
            let parsed =
                ureq::Proxy::new(&url).map_err(|e| format!("Invalid proxy configuration: {e}"))?;
            Ok(builder.proxy(Some(parsed)))
        }
    }
}

/// Returns the formatted proxy URI (`scheme://[user:pass@]host:port`) when Custom proxy is enabled.
pub fn proxy_url_for_tools(proxy: &ProxyConfig) -> Result<Option<String>, String> {
    match proxy.mode {
        ProxyMode::Custom => Ok(Some(build_custom_proxy_url(proxy)?)),
        ProxyMode::Direct | ProxyMode::System => Ok(None),
    }
}

/// Returns a safe, password-masked summary of the active proxy for UI badges and logs.
pub fn proxy_display_url(proxy: &ProxyConfig) -> String {
    match proxy.mode {
        ProxyMode::Direct => "Direct (No Proxy)".into(),
        ProxyMode::System => "System / Environment Proxy".into(),
        ProxyMode::Custom => {
            let scheme = proxy.scheme.scheme_str();
            let host = proxy.host.trim();
            if host.is_empty() {
                return format!("{scheme}://<unset>:{}", proxy.port);
            }
            if !proxy.username.trim().is_empty() {
                format!(
                    "{scheme}://{}:***@{host}:{}",
                    proxy.username.trim(),
                    proxy.port
                )
            } else {
                format!("{scheme}://{host}:{}", proxy.port)
            }
        }
    }
}

/// Applies proxy environment variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`) to child commands.
pub fn apply_proxy_env(cmd: &mut Command, proxy: &ProxyConfig) {
    if proxy.mode != ProxyMode::Custom {
        return;
    }
    let Ok(url) = build_custom_proxy_url(proxy) else {
        return;
    };
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        cmd.env(key, &url);
    }
    let bypass = proxy.no_proxy.trim();
    if !bypass.is_empty() {
        cmd.env("NO_PROXY", bypass);
        cmd.env("no_proxy", bypass);
    }
}

/// Removes any raw or percent-encoded proxy password from error strings before displaying or copying.
pub fn sanitize_error_text(text: &str, proxy: &ProxyConfig) -> String {
    let mut cleaned = text.to_string();
    if !proxy.password.is_empty() {
        cleaned = cleaned.replace(&proxy.password, "***");
        let encoded = percent_encode_userinfo(&proxy.password);
        if encoded != proxy.password {
            cleaned = cleaned.replace(&encoded, "***");
        }
    }
    cleaned
}

/// Tests outbound connectivity using the active proxy configuration and returns latency on success.
pub fn test_proxy_connection(proxy: &ProxyConfig) -> Result<String, String> {
    let started = Instant::now();
    let agent = build_http_agent(proxy, 12)?;
    let resp = agent
        .get("https://api.github.com/zen")
        .header("User-Agent", &format!("AiPatch/{APP_VERSION}"))
        .call()
        .map_err(|e| sanitize_error_text(&format!("Connection failed: {e}"), proxy))?;

    let status = resp.status();
    let ms = started.elapsed().as_millis();
    Ok(format!(
        "Connected via {} (HTTP {}, {} ms)",
        proxy_display_url(proxy),
        status.as_u16(),
        ms
    ))
}

fn build_custom_proxy_url(proxy: &ProxyConfig) -> Result<String, String> {
    let host = proxy.host.trim();
    if host.is_empty() {
        return Err("Proxy host cannot be empty.".into());
    }
    if host.chars().any(|c| c.is_whitespace()) {
        return Err("Proxy host cannot contain whitespace.".into());
    }
    if proxy.port == 0 {
        return Err("Proxy port must be between 1 and 65535.".into());
    }

    let scheme = proxy.scheme.scheme_str();
    let host_fmt = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };

    let user = proxy.username.trim();
    if user.is_empty() {
        Ok(format!("{scheme}://{host_fmt}:{}", proxy.port))
    } else {
        let enc_user = percent_encode_userinfo(user);
        let enc_pass = percent_encode_userinfo(&proxy.password);
        Ok(format!(
            "{scheme}://{enc_user}:{enc_pass}@{host_fmt}:{}",
            proxy.port
        ))
    }
}

fn percent_encode_userinfo(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if unreserved {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProxyScheme;

    #[test]
    fn custom_proxy_url_encodes_special_credentials_and_masks_display() {
        let cfg = ProxyConfig {
            mode: ProxyMode::Custom,
            scheme: ProxyScheme::Socks5h,
            host: "127.0.0.1".into(),
            port: 10808,
            username: "my user".into(),
            password: "p@ss:w/rd%1".into(),
            no_proxy: "localhost".into(),
            apply_to_shell: true,
        };

        let url = proxy_url_for_tools(&cfg).unwrap().unwrap();
        assert_eq!(
            url,
            "socks5h://my%20user:p%40ss%3Aw%2Frd%251@127.0.0.1:10808"
        );

        let display = proxy_display_url(&cfg);
        assert!(display.contains("my user:***@127.0.0.1:10808"));
        assert!(!display.contains("p@ss"));

        let sanitized = sanitize_error_text(&format!("failed connecting to {url}"), &cfg);
        assert!(!sanitized.contains("p%40ss"));
        assert!(sanitized.contains("***"));
    }

    #[test]
    fn builds_direct_and_socks5h_agents_without_error() {
        let direct = ProxyConfig::default();
        assert!(build_http_agent(&direct, 10).is_ok());

        let socks = ProxyConfig {
            mode: ProxyMode::Custom,
            scheme: ProxyScheme::Socks5h,
            host: "127.0.0.1".into(),
            port: 1080,
            ..Default::default()
        };
        assert!(build_http_agent(&socks, 10).is_ok());
    }
}
