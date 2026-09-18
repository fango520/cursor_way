//! Reads Cursor Agent's Run Mode without modifying Cursor files.
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection};

const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_LOG_FILES: usize = 12;
const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;
const SANDBOX_AUTO_RUN_KEY: &str = "cursor/sandboxAutoRunSettingEnabled";
const APPLICATION_USER_KEY: &str =
    "src.vs.platform.reactivestorage.browser.reactiveStorageServiceImpl.persistentStorage.applicationUser";
const RUN_EVERYTHING_KEY: &str = "composerState.yoloEnableRunEverything";

#[derive(Clone, Debug, Default, Serialize)]
pub struct CursorRunModeStatus {
    pub os: &'static str,
    pub detected: bool,
    pub run_everything: bool,
    pub needs_run_everything: bool,
    pub source: String,
    pub run_mode: String,
    pub approval_mode: String,
    pub user_configured_policy_type: String,
    pub sandbox_auto_run_setting_known: bool,
    pub sandbox_auto_run_setting_enabled: bool,
    pub state_db_path: String,
    pub latest_log_path: String,
    pub latest_log_time: String,
    pub recent_sandbox_unsupported_error: bool,
    pub warning: String,
    pub error: String,
}

#[derive(Default)]
struct LogSnapshot {
    approval_mode: String,
    policy_type: String,
    latest_path: String,
    latest_time: Option<SystemTime>,
    sandbox_unsupported: bool,
}

#[derive(Deserialize)]
struct ApplicationUser {
    #[serde(rename = "composerState")]
    composer_state: Option<ComposerState>,
}

#[derive(Deserialize)]
struct ComposerState {
    #[serde(rename = "yoloEnableRunEverything")]
    run_everything: Option<bool>,
}

/// Detects the setting using Cursor's current state key, its older state key,
/// and recent Agent Exec logs as a read-only fallback.
pub async fn detect() -> CursorRunModeStatus {
    let mut status = CursorRunModeStatus {
        os: std::env::consts::OS,
        ..CursorRunModeStatus::default()
    };
    let state_path = cursor_state_db_path();
    let mut explicit_known = false;

    if let Some(path) = state_path {
        status.state_db_path = path.display().to_string();
        match read_sandbox_auto_run_setting(&path).await {
            Ok(Some(enabled)) => {
                explicit_known = true;
                status.detected = true;
                status.source = SANDBOX_AUTO_RUN_KEY.into();
                status.sandbox_auto_run_setting_known = true;
                status.sandbox_auto_run_setting_enabled = enabled;
                status.run_everything = !enabled;
                status.run_mode = if enabled {
                    "protected"
                } else {
                    "run_everything"
                }
                .into();
            }
            Ok(None) => match read_legacy_run_everything_setting(&path).await {
                Ok(Some(enabled)) => {
                    explicit_known = true;
                    status.detected = true;
                    status.source = RUN_EVERYTHING_KEY.into();
                    status.run_everything = enabled;
                    status.run_mode = if enabled {
                        "run_everything"
                    } else {
                        "protected"
                    }
                    .into();
                }
                Ok(None) => {}
                Err(error) => status.error = error,
            },
            Err(error) => status.error = error,
        }
    }

    let logs = read_recent_logs();
    if !logs.approval_mode.is_empty() || !logs.policy_type.is_empty() {
        if !explicit_known {
            status.detected = true;
            status.source = append_source(&status.source, "agent_exec_log");
            status.approval_mode = logs.approval_mode.clone();
            status.user_configured_policy_type = logs.policy_type.clone();
            status.run_everything = logs.policy_type.eq_ignore_ascii_case("insecure_none")
                || logs.approval_mode.eq_ignore_ascii_case("unrestricted");
            status.run_mode = if status.run_everything {
                "run_everything"
            } else {
                "protected"
            }
            .into();
        }
        if !logs.latest_path.is_empty() {
            status.latest_log_path = logs.latest_path;
        }
        if let Some(time) = logs.latest_time {
            status.latest_log_time = system_time_rfc3339(time);
        }
        if explicit_known {
            status.source = append_source(&status.source, "agent_exec_log");
        }
    }
    status.recent_sandbox_unsupported_error = logs.sandbox_unsupported;

    if status.run_mode.is_empty() && status.detected {
        status.run_mode = "unknown".into();
    }
    if status.os == "windows" && !status.run_everything {
        status.needs_run_everything = true;
        status.warning = "Cursor Agent Run Mode 当前不是 Run Everything，Windows 下可能阻塞 MCP/终端执行。请到 Cursor Settings -> Agent -> Run Mode 选择 Run Everything。".into();
    }
    status
}

fn cursor_state_db_path() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    match std::env::consts::OS {
        "macos" => {
            Some(home.join("Library/Application Support/Cursor/User/globalStorage/state.vscdb"))
        }
        "windows" => Some(
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData/Roaming"))
                .join("Cursor/User/globalStorage/state.vscdb"),
        ),
        "linux" => Some(
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("Cursor/User/globalStorage/state.vscdb"),
        ),
        _ => None,
    }
}

async fn read_sandbox_auto_run_setting(path: &Path) -> Result<Option<bool>, String> {
    let Some(raw) = read_state_value(path, SANDBOX_AUTO_RUN_KEY).await? else {
        return Ok(None);
    };
    parse_bool_value(&raw)
        .map(Some)
        .ok_or_else(|| "解析 Cursor Run Mode 状态失败：sandbox 设置不是布尔值".into())
}

async fn read_legacy_run_everything_setting(path: &Path) -> Result<Option<bool>, String> {
    let Some(raw) = read_state_value(path, APPLICATION_USER_KEY).await? else {
        return Ok(None);
    };
    let payload: ApplicationUser = serde_json::from_slice(&raw)
        .map_err(|error| format!("解析 Cursor Run Mode 状态失败：{error}"))?;
    Ok(payload
        .composer_state
        .and_then(|state| state.run_everything))
}

async fn read_state_value(path: &Path, key: &str) -> Result<Option<Vec<u8>>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .create_if_missing(false)
        .busy_timeout(SQLITE_BUSY_TIMEOUT);
    let mut connection = SqliteConnection::connect_with(&options)
        .await
        .map_err(|error| format!("连接 Cursor 状态库失败：{error}"))?;
    sqlx::query_scalar::<_, Vec<u8>>("SELECT value FROM ItemTable WHERE key = ?")
        .bind(key)
        .fetch_optional(&mut connection)
        .await
        .map_err(|error| format!("读取 Cursor 状态库失败：{error}"))
}

fn parse_bool_value(raw: &[u8]) -> Option<bool> {
    match std::str::from_utf8(raw)
        .ok()?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        value => serde_json::from_str(value).ok(),
    }
}

fn read_recent_logs() -> LogSnapshot {
    let Some(root) = cursor_logs_root() else {
        return LogSnapshot::default();
    };
    let mut files = Vec::new();
    collect_log_files(&root, &mut files);
    files.sort_by(|left, right| right.1.cmp(&left.1));
    files.truncate(MAX_LOG_FILES);
    files.sort_by(|left, right| left.1.cmp(&right.1));

    let mut snapshot = LogSnapshot::default();
    for (path, modified) in files {
        scan_log_file(&path, modified, &mut snapshot);
    }
    snapshot
}

fn cursor_logs_root() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    match std::env::consts::OS {
        "macos" => Some(home.join("Library/Application Support/Cursor/logs")),
        "windows" => Some(
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData/Roaming"))
                .join("Cursor/logs"),
        ),
        "linux" => Some(
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("Cursor/logs"),
        ),
        _ => None,
    }
}

fn collect_log_files(root: &Path, files: &mut Vec<(PathBuf, SystemTime)>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            collect_log_files(&path, files);
            continue;
        }
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        let wanted = name.to_ascii_lowercase().ends_with(".log")
            && (name.contains("Cursor Agent Exec")
                || name.contains("Cursor Structured Logs")
                || name.eq_ignore_ascii_case("exthost.log")
                || name.eq_ignore_ascii_case("renderer.log"));
        if wanted {
            if let Ok(modified) = metadata.modified() {
                files.push((path, modified));
            }
        }
    }
}

fn scan_log_file(path: &Path, modified: SystemTime, snapshot: &mut LogSnapshot) {
    let Ok(file) = File::open(path) else { return };
    let reader = BufReader::new(file).take(MAX_LOG_BYTES);
    for line in reader.lines().map_while(Result::ok) {
        if line.contains("SandboxUnsupportedError")
            || line.contains("Sandbox policy 'workspace_readwrite' is not supported")
        {
            snapshot.sandbox_unsupported = true;
        }
        if let Some(value) = json_string_field(&line, "approvalMode") {
            snapshot.approval_mode = value;
            snapshot.latest_path = path.display().to_string();
            snapshot.latest_time = Some(modified);
        }
        if let Some(value) = json_string_field(&line, "userConfiguredPolicyType") {
            snapshot.policy_type = value;
            snapshot.latest_path = path.display().to_string();
            snapshot.latest_time = Some(modified);
        }
    }
}

fn json_string_field(line: &str, key: &str) -> Option<String> {
    let marker = format!("\"{key}\"");
    let start = line.find(&marker)? + marker.len();
    let colon = line[start..].find(':')? + start + 1;
    let rest = line[colon..].trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].trim().to_owned())
}

fn append_source(current: &str, source: &str) -> String {
    if current.is_empty() {
        source.into()
    } else if current.split(',').any(|item| item == source) {
        current.into()
    } else {
        format!("{current},{source}")
    }
}

fn system_time_rfc3339(value: SystemTime) -> String {
    let duration = value
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    chrono::DateTime::<chrono::Utc>::from_timestamp(
        duration.as_secs() as i64,
        duration.subsec_nanos(),
    )
    .map(|time| time.to_rfc3339())
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_boolean_state_values() {
        assert_eq!(parse_bool_value(b"true"), Some(true));
        assert_eq!(parse_bool_value(b"0"), Some(false));
        assert_eq!(parse_bool_value(br#"false"#), Some(false));
        assert_eq!(parse_bool_value(b"unknown"), None);
    }

    #[test]
    fn extracts_fields_from_structured_log_lines() {
        assert_eq!(
            json_string_field(
                r#"prefix "approvalMode": "unrestricted" suffix"#,
                "approvalMode"
            ),
            Some("unrestricted".into())
        );
        assert_eq!(json_string_field("{}", "approvalMode"), None);
    }
}
