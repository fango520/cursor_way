//! Inspects and gracefully restarts the Cursor desktop process for an explicit takeover.

use std::time::Duration;
use tokio::process::Command;

use crate::{Error, Result};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn hide_console(command: &mut Command) {
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(target_os = "linux")]
fn linux_command(program: &str) -> Command {
    if std::env::var_os("FLATPAK_ID").is_some() {
        let mut command = Command::new("flatpak-spawn");
        command.arg("--host").arg(program);
        command
    } else {
        Command::new(program)
    }
}

#[cfg(target_os = "windows")]
const GRACEFUL_CLOSE_TIMEOUT: Duration = Duration::from_secs(8);
#[cfg(not(target_os = "windows"))]
const GRACEFUL_CLOSE_TIMEOUT: Duration = Duration::from_secs(45);

pub async fn cursor_running() -> Result<bool> {
    cursor_running_platform().await
}

#[derive(Default)]
pub struct CursorInstallationInfo {
    pub version: Option<String>,
    pub install_path: Option<String>,
}

pub async fn cursor_installation_info() -> CursorInstallationInfo {
    cursor_installation_info_platform().await
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn command_stdout(mut command: Command) -> Option<String> {
    let output = command.output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!stdout.is_empty()).then_some(stdout)
}

async fn command_version(mut command: Command) -> Option<String> {
    let output = command.output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    parse_cursor_version(&String::from_utf8_lossy(&output.stdout))
}

fn parse_cursor_version(output: &str) -> Option<String> {
    output.split_whitespace().find_map(|part| {
        let version = part.trim_matches(|character: char| {
            !character.is_ascii_alphanumeric() && !matches!(character, '.' | '+' | '-')
        });
        (version
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_digit())
            && version.contains('.')
            && version
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || ".+-".contains(character)))
        .then(|| version.to_owned())
    })
}

pub async fn close_cursor_for_restart() -> Result<Option<String>> {
    if !cursor_running_platform().await? {
        return Ok(None);
    }
    let executable = cursor_executable().await?.ok_or_else(|| {
        Error::Config(
            "Cursor is running, but its executable could not be located; it was left open".into(),
        )
    })?;

    #[cfg(target_os = "windows")]
    {
        let close_result = request_cursor_close().await;
        let gracefully_closed = if close_result.is_ok() {
            wait_for_cursor_exit(GRACEFUL_CLOSE_TIMEOUT).await?
        } else {
            false
        };
        if !gracefully_closed {
            if let Err(error) = close_result {
                tracing::warn!(%error, "Cursor did not accept a graceful close request");
            } else {
                tracing::warn!(
                    timeout_seconds = GRACEFUL_CLOSE_TIMEOUT.as_secs(),
                    "Cursor did not exit after a graceful close request; forcing restart"
                );
            }
            force_close_cursor().await?;
            if !wait_for_cursor_exit(Duration::from_secs(12)).await? {
                return Err(Error::Config(
                    "Cursor remained open after the forced restart attempt. Close Cursor manually and try again".into(),
                ));
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        request_cursor_close().await?;
        if !wait_for_cursor_exit(GRACEFUL_CLOSE_TIMEOUT).await? {
            return Err(Error::Config(format!(
                "Cursor did not close within {} seconds. Close it manually and try again",
                GRACEFUL_CLOSE_TIMEOUT.as_secs()
            )));
        }
    }

    Ok(Some(executable))
}

pub async fn reopen_cursor_after_restart(executable: Option<String>) -> Result<()> {
    if let Some(executable) = executable {
        launch_cursor(&executable).await?;
    }
    Ok(())
}

async fn wait_for_cursor_exit(timeout: Duration) -> Result<bool> {
    wait_until_stopped(timeout, cursor_running_platform).await
}

async fn wait_until_stopped<F, Fut>(timeout: Duration, mut is_running: F) -> Result<bool>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<bool>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if !is_running().await? {
            return Ok(true);
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

#[cfg(target_os = "windows")]
async fn cursor_running_platform() -> Result<bool> {
    let mut list = Command::new("tasklist");
    hide_console(&mut list);
    let processes = list
        .args(["/FI", "IMAGENAME eq Cursor.exe", "/NH", "/FO", "CSV"])
        .output()
        .await?;
    if !processes.status.success() {
        return Err(Error::Config(
            "failed to inspect the Cursor.exe process".into(),
        ));
    }
    Ok(String::from_utf8_lossy(&processes.stdout)
        .to_ascii_lowercase()
        .contains("cursor.exe"))
}

#[cfg(target_os = "windows")]
async fn cursor_executable() -> Result<Option<String>> {
    let mut powershell = windows_powershell();
    let output = powershell
        .args([
            "-Command",
            "(Get-Process -Name Cursor -ErrorAction SilentlyContinue | Where-Object MainWindowHandle -ne 0 | Select-Object -First 1 -ExpandProperty Path)",
        ])
        .output()
        .await?;
    if output.status.success() {
        let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !path.is_empty() {
            return Ok(Some(path));
        }
    }
    let candidates = [
        std::env::var("LOCALAPPDATA")
            .ok()
            .map(|value| format!("{value}\\Programs\\cursor\\Cursor.exe")),
        std::env::var("ProgramFiles")
            .ok()
            .map(|value| format!("{value}\\Cursor\\Cursor.exe")),
    ];
    Ok(candidates
        .into_iter()
        .flatten()
        .find(|candidate| std::path::Path::new(candidate).exists()))
}

#[cfg(target_os = "windows")]
async fn cursor_installation_info_platform() -> CursorInstallationInfo {
    let Ok(Some(executable)) = cursor_executable().await else {
        return CursorInstallationInfo::default();
    };
    let mut powershell = windows_powershell();
    powershell.env("CURSOR_EXECUTABLE_PATH", &executable).args([
        "-Command",
        "(Get-Item -LiteralPath $env:CURSOR_EXECUTABLE_PATH).VersionInfo.ProductVersion",
    ]);
    CursorInstallationInfo {
        version: command_version(powershell).await,
        install_path: Some(executable),
    }
}

#[cfg(target_os = "windows")]
async fn request_cursor_close() -> Result<()> {
    let mut powershell = windows_powershell();
    let output = powershell
        .args([
            "-Command",
            "$ErrorActionPreference='Stop'; $targets = @(Get-Process -Name Cursor -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 }); $failed = @(); foreach ($process in $targets) { if (-not $process.CloseMainWindow()) { $failed += $process.Id } }; if ($failed.Count -gt 0) { [Console]::Error.WriteLine(('Cursor rejected the close request for process IDs: ' + ($failed -join ', '))); exit 2 }",
        ])
        .output()
        .await?;
    if output.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let detail = if detail.is_empty() {
            "the close request was rejected".to_owned()
        } else {
            detail
        };
        Err(Error::Config(format!(
            "Windows could not request Cursor to close cleanly: {detail}"
        )))
    }
}

#[cfg(target_os = "windows")]
async fn force_close_cursor() -> Result<()> {
    if !cursor_running_platform().await? {
        return Ok(());
    }

    let mut taskkill = Command::new("taskkill");
    hide_console(&mut taskkill);
    let output = taskkill
        .args(["/F", "/T", "/IM", "Cursor.exe"])
        .output()
        .await?;
    if output.status.success() || !cursor_running_platform().await? {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(Error::Config(format!(
            "Windows could not end the Cursor process tree: {}",
            if detail.is_empty() {
                "taskkill failed"
            } else {
                detail.as_str()
            }
        )))
    }
}

#[cfg(target_os = "windows")]
fn windows_powershell() -> Command {
    let mut command = Command::new("powershell.exe");
    hide_console(&mut command);
    command.args(["-NoLogo", "-NoProfile", "-NonInteractive"]);
    command
}

#[cfg(target_os = "windows")]
async fn launch_cursor(executable: &str) -> Result<()> {
    let mut launch = Command::new(executable);
    hide_console(&mut launch);
    launch.spawn()?;
    Ok(())
}

#[cfg(target_os = "macos")]
async fn cursor_running_platform() -> Result<bool> {
    let result = Command::new("pgrep")
        .args(["-x", "Cursor"])
        .status()
        .await?;
    match result.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(Error::Config("failed to inspect the Cursor process".into())),
    }
}

#[cfg(target_os = "linux")]
async fn cursor_running_platform() -> Result<bool> {
    for name in ["cursor", "Cursor"] {
        let result = linux_command("pgrep").args(["-x", name]).status().await?;
        if result.success() {
            return Ok(true);
        }
        if result.code() != Some(1) {
            return Err(Error::Config("failed to inspect the Cursor process".into()));
        }
    }
    Ok(false)
}

#[cfg(target_os = "macos")]
async fn cursor_executable() -> Result<Option<String>> {
    Ok(Some("Cursor".into()))
}

#[cfg(target_os = "macos")]
async fn cursor_installation_info_platform() -> CursorInstallationInfo {
    let mut bundles = vec![std::path::PathBuf::from("/Applications/Cursor.app")];
    if let Some(home) = std::env::var_os("HOME") {
        bundles.push(std::path::PathBuf::from(home).join("Applications/Cursor.app"));
    }
    let mut install_path = None;
    let mut version = None;
    for bundle in bundles {
        let plist = bundle.join("Contents/Info.plist");
        if !plist.is_file() {
            continue;
        }
        install_path = Some(bundle.to_string_lossy().into_owned());
        let mut plist_buddy = Command::new("/usr/libexec/PlistBuddy");
        plist_buddy
            .args(["-c", "Print :CFBundleShortVersionString"])
            .arg(plist);
        version = command_version(plist_buddy).await;
        if version.is_some() {
            break;
        }
    }

    if version.is_none() {
        let mut cursor_cli = Command::new("cursor");
        cursor_cli.arg("--version");
        version = command_version(cursor_cli).await;
    }
    if install_path.is_none() {
        let mut which = Command::new("which");
        which.arg("cursor");
        install_path = command_stdout(which).await;
    }

    CursorInstallationInfo {
        version,
        install_path,
    }
}

#[cfg(target_os = "linux")]
async fn cursor_executable() -> Result<Option<String>> {
    Ok(Some("cursor".into()))
}

#[cfg(target_os = "linux")]
async fn cursor_installation_info_platform() -> CursorInstallationInfo {
    let mut cursor = linux_command("cursor");
    cursor.arg("--version");
    let version = command_version(cursor).await;
    let mut which = linux_command("which");
    which.arg("cursor");
    let install_path = command_stdout(which).await;
    CursorInstallationInfo {
        version,
        install_path,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
async fn cursor_installation_info_platform() -> CursorInstallationInfo {
    CursorInstallationInfo::default()
}

#[cfg(target_os = "macos")]
async fn request_cursor_close() -> Result<()> {
    let result = Command::new("osascript")
        .args(["-e", "tell application \"Cursor\" to quit"])
        .status()
        .await?;
    if result.success() {
        Ok(())
    } else {
        Err(Error::Config(
            "macOS could not request Cursor to quit cleanly".into(),
        ))
    }
}

#[cfg(target_os = "linux")]
async fn request_cursor_close() -> Result<()> {
    for name in ["cursor", "Cursor"] {
        let result = linux_command("pkill")
            .args(["-TERM", "-x", name])
            .status()
            .await?;
        if result.success() {
            return Ok(());
        }
        if result.code() != Some(1) {
            return Err(Error::Config(
                "Linux could not request Cursor to close cleanly".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
async fn launch_cursor(executable: &str) -> Result<()> {
    Command::new("open").args(["-a", executable]).spawn()?;
    Ok(())
}

#[cfg(target_os = "linux")]
async fn launch_cursor(executable: &str) -> Result<()> {
    linux_command(executable).spawn()?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
async fn cursor_running_platform() -> Result<bool> {
    Err(Error::Config(format!(
        "inspecting Cursor is unsupported on {}",
        std::env::consts::OS
    )))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
async fn cursor_executable() -> Result<Option<String>> {
    Ok(None)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
async fn request_cursor_close() -> Result<()> {
    Err(Error::Config(format!(
        "restarting Cursor is unsupported on {}",
        std::env::consts::OS
    )))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
async fn launch_cursor(_: &str) -> Result<()> {
    Err(Error::Config(format!(
        "restarting Cursor is unsupported on {}",
        std::env::consts::OS
    )))
}

#[cfg(test)]
mod tests {
    use super::{parse_cursor_version, wait_until_stopped};
    use std::time::Duration;

    #[test]
    fn parses_cursor_cli_and_file_version_output() {
        assert_eq!(parse_cursor_version("3.10.20"), Some("3.10.20".into()));
        assert_eq!(
            parse_cursor_version("Cursor 3.10.20\ncommit abcdef\nx64"),
            Some("3.10.20".into())
        );
        assert_eq!(
            parse_cursor_version("3.10.20-beta.1"),
            Some("3.10.20-beta.1".into())
        );
        assert_eq!(parse_cursor_version("version unavailable"), None);
    }

    #[tokio::test]
    async fn wait_completes_when_the_restart_target_is_closed() {
        let result = wait_until_stopped(Duration::from_secs(1), || async { Ok(false) }).await;

        assert!(result.unwrap());
    }

    #[tokio::test]
    async fn wait_times_out_when_the_restart_target_stays_open() {
        let result =
            wait_until_stopped(Duration::ZERO, || async { Ok::<bool, crate::Error>(true) }).await;

        assert!(!result.unwrap());
    }
}
