//! Resolves the Linux system CA location in the same environment for installation and detection.
use std::process::Command;

use crate::{Error, Result};

const LOCATE_ANCHOR: &str = r#"
if [ -d /etc/pki/ca-trust/source/anchors ]; then
    anchor_dir=/etc/pki/ca-trust/source/anchors
elif [ -d /etc/ca-certificates/trust-source/anchors ]; then
    anchor_dir=/etc/ca-certificates/trust-source/anchors
else
    anchor_dir=/usr/local/share/ca-certificates
fi
anchor="$anchor_dir/cursor-way-local-ca.crt"
"#;

pub(super) fn install_command(quoted_cert_path: &str) -> String {
    format!(
        "sudo sh -c 'set -eu\n{LOCATE_ANCHOR}\n\
         cp -- \"$1\" \"$anchor\"\n\
         if [ \"$anchor_dir\" = /usr/local/share/ca-certificates ]; then\n\
             update-ca-certificates\n\
         else\n\
             update-ca-trust extract\n\
         fi' cursor-way '{quoted_cert_path}'"
    )
}

pub(super) fn is_installed(cert: &str) -> Result<bool> {
    let mut command = if std::env::var_os("FLATPAK_ID").is_some() {
        let mut command = Command::new("flatpak-spawn");
        command.args(["--host", "sh"]);
        command
    } else {
        Command::new("sh")
    };
    let output = command
        .args([
            "-c",
            &format!("{LOCATE_ANCHOR}\nif [ -f \"$anchor\" ]; then exec cat -- \"$anchor\"; fi"),
        ])
        .output()?;

    if !output.status.success() {
        return Err(Error::Config(format!(
            "read Linux system CA: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim() == cert.trim())
}
