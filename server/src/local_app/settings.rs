//! Integrates local application settings.
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{config::managed_data_dir, Error, Result};

const KEYS: [&str; 6] = [
    "http.proxy",
    "http.proxyKerberosServicePrincipal",
    "http.proxySupport",
    "cursor.general.disableHttp2",
    "http.experimental.systemCertificatesV2",
    "http.noProxy",
];

type Settings = BTreeMap<String, Value>;

pub(super) struct ProxySettings {
    path: PathBuf,
    journal: PathBuf,
}

#[derive(Deserialize, Serialize)]
struct Takeover {
    before: Settings,
    applied: Settings,
}

impl ProxySettings {
    pub(super) fn managed() -> Result<Self> {
        Ok(Self {
            path: path()?,
            journal: managed_data_dir()?.join("cursor-proxy-settings.json"),
        })
    }

    pub(super) fn apply(&self, proxy_url: &str) -> Result<()> {
        // Finish any previous takeover before saving a new baseline. A crash
        // between writing the new journal and settings must leave no old proxy.
        self.restore()?;
        let mut settings = read(&self.path)?;
        let takeover = Takeover {
            before: KEYS
                .into_iter()
                .filter_map(|key| settings.get(key).map(|value| (key.into(), value.clone())))
                .collect(),
            applied: overrides(proxy_url),
        };
        write(&self.journal, &takeover)?;
        for key in KEYS {
            set(&mut settings, key, takeover.applied.get(key));
        }
        write(&self.path, &settings)
    }

    pub(super) fn restore(&self) -> Result<()> {
        let takeover: Takeover = match fs::read(&self.journal) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let mut settings = read(&self.path)?;
        let mut changed = false;
        for key in KEYS {
            let current = settings.get(key);
            let before = takeover.before.get(key);
            if current == takeover.applied.get(key) && current != before {
                set(&mut settings, key, before);
                changed = true;
            }
        }
        if changed {
            write(&self.path, &settings)?;
        }
        fs::remove_file(&self.journal)?;
        Ok(())
    }

    pub(super) fn matches(&self, proxy_url: &str) -> Result<bool> {
        if !self.journal.try_exists()? {
            return Ok(false);
        }
        let settings = read(&self.path)?;
        let applied = overrides(proxy_url);
        Ok(KEYS
            .into_iter()
            .all(|key| settings.get(key) == applied.get(key)))
    }
}

fn path() -> Result<PathBuf> {
    let home = dirs::home_dir()
        .ok_or_else(|| Error::Config("cannot resolve user home directory".into()))?;
    match std::env::consts::OS {
        "macos" => Ok(home.join("Library/Application Support/Cursor/User/settings.json")),
        "windows" => Ok(std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("Cursor/User/settings.json")),
        "linux" => Ok(std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("Cursor/User/settings.json")),
        platform => Err(Error::Config(format!(
            "Cursor settings are unsupported on {platform}"
        ))),
    }
}

fn read(path: &Path) -> Result<Settings> {
    let data = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Settings::new()),
        Err(error) => return Err(error.into()),
    };
    if data.trim().is_empty() {
        return Ok(Settings::new());
    }
    json5::from_str(&data)
        .map_err(|error| Error::Config(format!("parse Cursor settings JSONC: {error}")))
}

fn write(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Config("Cursor settings path has no parent directory".into()))?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn set(settings: &mut Settings, key: &str, value: Option<&Value>) {
    if let Some(value) = value {
        settings.insert(key.into(), value.clone());
    } else {
        settings.remove(key);
    }
}

fn overrides(proxy_url: &str) -> Settings {
    Settings::from([
        ("http.proxy".into(), Value::String(proxy_url.into())),
        (
            "http.proxyKerberosServicePrincipal".into(),
            Value::String(proxy_url.into()),
        ),
        ("http.proxySupport".into(), Value::String("on".into())),
        ("cursor.general.disableHttp2".into(), Value::Bool(true)),
        (
            "http.experimental.systemCertificatesV2".into(),
            Value::Bool(true),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PROXY: &str = "http://127.0.0.1:61234";

    fn fixture(dir: &Path) -> ProxySettings {
        ProxySettings {
            path: dir.join("settings.json"),
            journal: dir.join("cursor-proxy-settings.json"),
        }
    }

    #[test]
    fn shutdown_without_takeover_leaves_user_proxy_and_jsonc_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let settings = fixture(dir.path());
        let original = r#"{"http.proxy":"http://127.0.0.1:7890","http.proxySupport":"on","cursor.general.disableHttp2":true,"http.experimental.systemCertificatesV2":true, // user settings
}"#;
        fs::write(&settings.path, original).unwrap();

        settings.restore().unwrap();

        assert_eq!(fs::read_to_string(&settings.path).unwrap(), original);
    }

    #[test]
    fn restores_owned_values_after_restart_and_preserves_user_edits() {
        let dir = tempfile::tempdir().unwrap();
        let settings = fixture(dir.path());
        write(
            &settings.path,
            &json!({
                "http.proxy": "http://example.invalid:8080",
                "http.noProxy": ["localhost"],
                "http.proxySupport": null,
                "editor.tabSize": 2
            }),
        )
        .unwrap();
        settings.apply(PROXY).unwrap();
        assert!(settings.matches(PROXY).unwrap());
        settings.apply(PROXY).unwrap();
        let mut during = read(&settings.path).unwrap();
        assert!(!during.contains_key("http.noProxy"));
        during.insert("http.proxy".into(), json!("http://example.invalid:9090"));
        during.insert("editor.tabSize".into(), json!(4));
        write(&settings.path, &during).unwrap();

        let restarted = fixture(dir.path());
        restarted.restore().unwrap();
        restarted.restore().unwrap();

        assert_eq!(
            serde_json::to_value(read(&settings.path).unwrap()).unwrap(),
            json!({
                "http.proxy": "http://example.invalid:9090",
                "http.noProxy": ["localhost"],
                "http.proxySupport": null,
                "editor.tabSize": 4
            })
        );
        assert!(!settings.journal.exists());
    }

    #[test]
    fn unfinished_apply_can_be_recovered_without_setting_the_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let settings = fixture(dir.path());
        let original = Settings::from([("http.proxy".into(), json!("http://localhost:7890"))]);
        write(&settings.path, &original).unwrap();
        write(
            &settings.journal,
            &Takeover {
                before: original.clone(),
                applied: overrides(PROXY),
            },
        )
        .unwrap();

        settings.restore().unwrap();
        assert_eq!(read(&settings.path).unwrap(), original);
        assert!(!settings.journal.exists());
    }
}
