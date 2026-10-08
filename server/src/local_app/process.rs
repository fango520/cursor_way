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

pub async fn cursor_running() -> Result<bool> {
    cursor_running_platform().await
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
    request_cursor_close().await?;
    wait_for_cursor_exit(Duration::from_secs(45)).await?;
    Ok(Some(executable))
}

pub async fn reopen_cursor_after_restart(executable: Option<String>) -> Result<()> {
    if let Some(executable) = executable {
        launch_cursor(&executable).await?;
    }
    Ok(())
}

async fn wait_for_cursor_exit(timeout: Duration) -> Result<()> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if !cursor_running_platform().await? {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::Config(
                "Cursor is still open. Save or close any confirmation dialogs, then try restarting again".into(),
            ));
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
    let mut powershell = Command::new("powershell.exe");
    hide_console(&mut powershell);
    let output = powershell
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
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
async fn request_cursor_close() -> Result<()> {
    let mut powershell = Command::new("powershell.exe");
    hide_console(&mut powershell);
    let output = powershell
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$ErrorActionPreference='Stop'; Get-Process -Name Cursor -ErrorAction SilentlyContinue | Where-Object MainWindowHandle -ne 0 | ForEach-Object { [void]$_.CloseMainWindow() }",
        ])
        .output()
        .await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(Error::Config(
            "Windows could not request Cursor to close cleanly".into(),
        ))
    }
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
        let result = Command::new("pgrep").args(["-x", name]).status().await?;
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

#[cfg(target_os = "linux")]
async fn cursor_executable() -> Result<Option<String>> {
    Ok(Some("cursor".into()))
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
    let result = Command::new("pkill")
        .args(["-TERM", "-x", "cursor"])
        .status()
        .await?;
    if result.success() || result.code() == Some(1) {
        Ok(())
    } else {
        let fallback = Command::new("pkill")
            .args(["-TERM", "-x", "Cursor"])
            .status()
            .await?;
        if fallback.success() || fallback.code() == Some(1) {
            Ok(())
        } else {
            Err(Error::Config(
                "Linux could not request Cursor to close cleanly".into(),
            ))
        }
    }
}

#[cfg(target_os = "macos")]
async fn launch_cursor(executable: &str) -> Result<()> {
    Command::new("open").args(["-a", executable]).spawn()?;
    Ok(())
}

#[cfg(target_os = "linux")]
async fn launch_cursor(executable: &str) -> Result<()> {
    Command::new(executable).spawn()?;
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
