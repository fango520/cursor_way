use std::{
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
};

use axum::{
    extract::Json,
    http::StatusCode,
    routing::{get, post},
    Router,
};
use serde::{Deserialize, Serialize};

const PRIMARY_DOMAIN: &str = "cursor.vei1.com";
const SECONDARY_DOMAIN: &str = "api.xai.vin";
// These are used only when the authorization service has not supplied an
// explicit per-domain address. Keeping the two values separate is important:
// the model service is not hosted on the authorization server.
const DEFAULT_LICENSE_SERVER_IP: &str = "165.154.68.243";
const DEFAULT_MODEL_SERVER_IP: &str = "198.44.55.194";
const MANAGED_BEGIN: &str = "# Cursor Way managed hosts begin";
const MANAGED_DISABLED_BEGIN: &str = "# Cursor Way managed hosts begin (disabled)";
const MANAGED_END: &str = "# Cursor Way managed hosts end";
const ORIGINAL_PREFIX: &str = "# Cursor Way disabled original: ";

type ApiError = (StatusCode, String);
type ApiResult<T> = std::result::Result<Json<T>, ApiError>;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HostsStatus {
    supported: bool,
    active: bool,
    license_server_ip: Option<String>,
    model_server_ip: Option<String>,
    path: String,
}

#[derive(Debug, Deserialize)]
struct ForceHostsRequest {
    #[serde(default)]
    license_server_ip: Option<String>,
    #[serde(default)]
    model_server_ip: Option<String>,
}

pub(crate) fn router() -> Router {
    Router::new()
        .route("/__byok-api__/api/desktop/hosts", get(status_handler))
        .route("/__byok-api__/api/desktop/hosts/force", post(force_handler))
        .route(
            "/__byok-api__/api/desktop/hosts/restore",
            post(restore_handler),
        )
}

async fn status_handler() -> ApiResult<HostsStatus> {
    Ok(Json(read_status().await.map_err(internal_error)?))
}

async fn force_handler(Json(request): Json<ForceHostsRequest>) -> ApiResult<HostsStatus> {
    let license_ip = match request.license_server_ip.as_deref().map(str::trim) {
        Some(value) if !value.is_empty() => value
            .parse::<IpAddr>()
            .map_err(|_| (StatusCode::BAD_REQUEST, "授权服务 IP 格式无效".into()))?,
        _ => default_license_server_ip(),
    };
    let model_ip = match request.model_server_ip.as_deref().map(str::trim) {
        Some(value) if !value.is_empty() => value
            .parse::<IpAddr>()
            .map_err(|_| (StatusCode::BAD_REQUEST, "模型服务 IP 格式无效".into()))?,
        _ => default_model_server_ip(),
    };
    update_hosts(move |content| force_hosts_content(content, license_ip, model_ip))
        .await
        .map_err(internal_error)?;
    Ok(Json(read_status().await.map_err(internal_error)?))
}

async fn restore_handler() -> ApiResult<HostsStatus> {
    update_hosts(restore_hosts_content)
        .await
        .map_err(internal_error)?;
    Ok(Json(read_status().await.map_err(internal_error)?))
}

fn internal_error(error: impl std::fmt::Display) -> ApiError {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

async fn read_status() -> std::io::Result<HostsStatus> {
    let Some(path) = hosts_path() else {
        return Ok(HostsStatus {
            supported: false,
            active: false,
            license_server_ip: None,
            model_server_ip: None,
            path: String::new(),
        });
    };
    let content = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    let (active, license_ip, model_ip) = parse_hosts_status(&content);
    Ok(HostsStatus {
        supported: true,
        active,
        license_server_ip: Some(
            license_ip
                .unwrap_or_else(default_license_server_ip)
                .to_string(),
        ),
        model_server_ip: Some(model_ip.unwrap_or_else(default_model_server_ip).to_string()),
        path: path.display().to_string(),
    })
}

fn default_license_server_ip() -> IpAddr {
    DEFAULT_LICENSE_SERVER_IP
        .parse()
        .expect("DEFAULT_LICENSE_SERVER_IP must be a valid IP address")
}

fn default_model_server_ip() -> IpAddr {
    DEFAULT_MODEL_SERVER_IP
        .parse()
        .expect("DEFAULT_MODEL_SERVER_IP must be a valid IP address")
}

async fn update_hosts(
    transform: impl FnOnce(&str) -> String + Send + 'static,
) -> std::io::Result<()> {
    let path = hosts_path().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "强制 HOST 仅支持 Windows 和 macOS",
        )
    })?;
    let content = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    let next = transform(&content);
    if next == content {
        return Ok(());
    }
    tokio::task::spawn_blocking(move || write_hosts_elevated(&path, &next))
        .await
        .map_err(|error| std::io::Error::other(format!("HOST 写入任务失败: {error}")))?
}

fn hosts_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        return Some(PathBuf::from(root).join("System32/drivers/etc/hosts"));
    }
    #[cfg(target_os = "macos")]
    {
        return Some(PathBuf::from("/etc/hosts"));
    }
    #[allow(unreachable_code)]
    None
}

#[cfg(target_os = "windows")]
fn write_hosts_elevated(path: &Path, content: &str) -> std::io::Result<()> {
    use std::process::Command;

    let directory = tempfile::tempdir()?;
    let replacement = directory.path().join("hosts");
    fs::write(&replacement, content)?;
    let script_path = directory.path().join("apply-hosts.ps1");
    let script = format!(
        "$ErrorActionPreference = 'Stop'\nCopy-Item -LiteralPath '{}' -Destination '{}' -Force\nipconfig /flushdns | Out-Null\n",
        powershell_literal(&replacement),
        powershell_literal(path),
    );
    fs::write(&script_path, script)?;
    let launch = format!(
        "$p = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -ArgumentList @('-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File','{}'); exit $p.ExitCode",
        powershell_literal(&script_path),
    );
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &launch,
        ])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "管理员授权已取消或 HOST 文件写入失败",
        ))
    }
}

#[cfg(target_os = "windows")]
fn powershell_literal(path: &Path) -> String {
    path.display().to_string().replace('\'', "''")
}

#[cfg(target_os = "macos")]
fn write_hosts_elevated(path: &Path, content: &str) -> std::io::Result<()> {
    use std::{io::Write, process::Command};

    let mut replacement = tempfile::NamedTempFile::new()?;
    replacement.write_all(content.as_bytes())?;
    replacement.flush()?;
    let command = format!(
        "cp {} {} && chmod 644 {} && dscacheutil -flushcache; killall -HUP mDNSResponder >/dev/null 2>&1 || true",
        shell_literal(replacement.path()),
        shell_literal(path),
        shell_literal(path),
    );
    let script = format!(
        "do shell script {} with administrator privileges",
        apple_script_literal(&command),
    );
    let status = Command::new("osascript").args(["-e", &script]).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "管理员授权已取消或 HOST 文件写入失败",
        ))
    }
}

#[cfg(target_os = "macos")]
fn shell_literal(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

#[cfg(target_os = "macos")]
fn apple_script_literal(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn write_hosts_elevated(_path: &Path, _content: &str) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "强制 HOST 仅支持 Windows 和 macOS",
    ))
}

fn force_hosts_content(content: &str, license_ip: IpAddr, model_ip: IpAddr) -> String {
    let newline = newline_style(content);
    let (base, _) = strip_managed_block(content);
    let mut kept = Vec::new();
    let mut originals = Vec::new();
    let mut residuals = Vec::new();
    for line in base {
        match remove_target_domains(&line) {
            Some(Some(residual)) => {
                originals.push(line);
                residuals.push(residual);
            }
            Some(None) => originals.push(line),
            None => kept.push(line),
        }
    }
    trim_trailing_empty_lines(&mut kept);
    if !kept.is_empty() {
        kept.push(String::new());
    }
    kept.push(MANAGED_BEGIN.into());
    kept.extend(
        originals
            .into_iter()
            .map(|line| format!("{ORIGINAL_PREFIX}{line}")),
    );
    kept.extend(residuals);
    kept.push(format!("{license_ip} {PRIMARY_DOMAIN}"));
    kept.push(format!("{model_ip} {SECONDARY_DOMAIN}"));
    kept.push(MANAGED_END.into());
    finish_lines(kept, newline)
}

fn restore_hosts_content(content: &str) -> String {
    let newline = newline_style(content);
    let (mut base, managed_ips) = strip_managed_block(content);
    let Some((license_ip, model_ip)) = managed_ips else {
        return content.to_owned();
    };
    trim_trailing_empty_lines(&mut base);
    if !base.is_empty() {
        base.push(String::new());
    }
    base.push(MANAGED_DISABLED_BEGIN.into());
    if let Some(license_ip) = license_ip {
        base.push(format!("# {license_ip} {PRIMARY_DOMAIN}"));
    }
    if let Some(model_ip) = model_ip {
        base.push(format!("# {model_ip} {SECONDARY_DOMAIN}"));
    }
    base.push(MANAGED_END.into());
    finish_lines(base, newline)
}

fn parse_hosts_status(content: &str) -> (bool, Option<IpAddr>, Option<IpAddr>) {
    let mut in_active_block = false;
    let mut primary = None;
    let mut secondary = None;
    for line in content.lines() {
        match line.trim() {
            MANAGED_BEGIN => {
                in_active_block = true;
                continue;
            }
            MANAGED_DISABLED_BEGIN => {
                in_active_block = false;
                continue;
            }
            MANAGED_END => {
                in_active_block = false;
                continue;
            }
            _ => {}
        }
        if !in_active_block {
            continue;
        }
        if let Some((ip, domains)) = parse_active_mapping(line) {
            if domains.iter().any(|domain| *domain == PRIMARY_DOMAIN) {
                primary = Some(ip);
            }
            if domains.iter().any(|domain| *domain == SECONDARY_DOMAIN) {
                secondary = Some(ip);
            }
        }
    }
    let active = primary.is_some() && secondary.is_some();
    (active, primary, secondary)
}

fn strip_managed_block(content: &str) -> (Vec<String>, Option<(Option<IpAddr>, Option<IpAddr>)>) {
    let mut output = Vec::new();
    let mut managed_license_ip = None;
    let mut managed_model_ip = None;
    let mut active_block_seen = false;
    let mut in_block = false;
    let mut active_block = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed == MANAGED_BEGIN {
            in_block = true;
            active_block = true;
            active_block_seen = true;
            continue;
        }
        if trimmed == MANAGED_DISABLED_BEGIN {
            in_block = true;
            active_block = false;
            continue;
        }
        if in_block && trimmed == MANAGED_END {
            in_block = false;
            active_block = false;
            continue;
        }
        if !in_block {
            output.push(line.to_owned());
            continue;
        }
        if let Some(original) = trimmed.strip_prefix(ORIGINAL_PREFIX) {
            output.push(original.to_owned());
        }
        if !active_block {
            continue;
        }
        if let Some((ip, domains)) = parse_active_mapping(trimmed) {
            if domains.iter().any(|domain| *domain == PRIMARY_DOMAIN) {
                managed_license_ip = Some(ip);
            }
            if domains.iter().any(|domain| *domain == SECONDARY_DOMAIN) {
                managed_model_ip = Some(ip);
            }
        }
    }
    (
        output,
        active_block_seen.then_some((managed_license_ip, managed_model_ip)),
    )
}

fn parse_active_mapping(line: &str) -> Option<(IpAddr, Vec<&str>)> {
    let content = line.split('#').next()?.trim();
    if content.is_empty() {
        return None;
    }
    let mut fields = content.split_whitespace();
    let ip = fields.next()?.parse::<IpAddr>().ok()?;
    let domains = fields.collect::<Vec<_>>();
    Some((ip, domains))
}

fn remove_target_domains(line: &str) -> Option<Option<String>> {
    let (ip, domains) = parse_active_mapping(line)?;
    if !domains
        .iter()
        .any(|domain| *domain == PRIMARY_DOMAIN || *domain == SECONDARY_DOMAIN)
    {
        return None;
    }
    let remaining = domains
        .into_iter()
        .filter(|domain| *domain != PRIMARY_DOMAIN && *domain != SECONDARY_DOMAIN)
        .collect::<Vec<_>>();
    if remaining.is_empty() {
        Some(None)
    } else {
        Some(Some(format!("{ip} {}", remaining.join(" "))))
    }
}

fn newline_style(content: &str) -> &'static str {
    if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn trim_trailing_empty_lines(lines: &mut Vec<String>) {
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
}

fn finish_lines(lines: Vec<String>, newline: &str) -> String {
    let mut content = lines.join(newline);
    content.push_str(newline);
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    fn license_ip() -> IpAddr {
        default_license_server_ip()
    }

    #[test]
    fn built_in_server_ips_are_valid_and_distinct() {
        assert_eq!(license_ip().to_string(), DEFAULT_LICENSE_SERVER_IP);
        assert_eq!(
            default_model_server_ip().to_string(),
            DEFAULT_MODEL_SERVER_IP
        );
        assert_ne!(license_ip(), default_model_server_ip());
    }

    #[test]
    fn force_is_repeatable_and_preserves_unrelated_lines() {
        let original = "127.0.0.1 localhost\n1.2.3.4 cursor.vei1.com other.local\n";
        let forced = force_hosts_content(original, license_ip(), default_model_server_ip());
        let repeated = force_hosts_content(&forced, license_ip(), default_model_server_ip());
        assert_eq!(forced, repeated);
        assert!(forced.contains("1.2.3.4 other.local"));
        assert!(
            forced.contains("# Cursor Way disabled original: 1.2.3.4 cursor.vei1.com other.local")
        );
        assert!(forced.contains("165.154.68.243 cursor.vei1.com"));
        assert!(forced.contains("198.44.55.194 api.xai.vin"));
        assert_eq!(
            parse_hosts_status(&forced),
            (true, Some(license_ip()), Some(default_model_server_ip()))
        );
    }

    #[test]
    fn restore_recovers_originals_and_comments_managed_mappings() {
        let original = "127.0.0.1 localhost\n1.2.3.4 cursor.vei1.com\n";
        let restored = restore_hosts_content(&force_hosts_content(
            original,
            license_ip(),
            default_model_server_ip(),
        ));
        assert!(restored.contains("1.2.3.4 cursor.vei1.com"));
        assert!(restored.contains("# 165.154.68.243 cursor.vei1.com"));
        assert!(restored.contains("# 198.44.55.194 api.xai.vin"));
        assert_eq!(parse_hosts_status(&restored), (false, None, None));
        assert_eq!(restore_hosts_content(&restored), restored);
    }

    #[test]
    fn restore_handles_legacy_single_ip_managed_block() {
        let legacy = format!(
            "127.0.0.1 localhost\n{MANAGED_BEGIN}\n165.154.68.243 {PRIMARY_DOMAIN}\n{MANAGED_END}\n"
        );
        let restored = restore_hosts_content(&legacy);
        assert!(restored.contains(&format!("# 165.154.68.243 {PRIMARY_DOMAIN}")));
        assert!(!restored.contains(SECONDARY_DOMAIN));
        assert_eq!(parse_hosts_status(&restored), (false, None, None));
    }
}
