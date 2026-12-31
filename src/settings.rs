// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Local model settings. Only the separate DPAPI blob contains key material.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, ensure};
use zeroize::Zeroizing;

use crate::{ai::Mode, platform::credentials};

const KEY: &str = "deepseek.key.dpapi";
const CONFIG: &str = "config.toml";
pub(crate) const MAX_KEY: usize = 512;

pub(crate) fn valid_key(key: &str) -> bool {
    (1..=MAX_KEY).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
}

#[derive(Clone)]
pub(crate) struct Store(Option<PathBuf>);

pub(crate) enum Change {
    Save(Zeroizing<String>),
    Delete,
    Enable(bool),
}

impl Store {
    #[cfg(not(test))]
    pub(crate) fn local() -> Self {
        Self(
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|root| root.join("Sovpet")),
        )
    }

    #[cfg(test)]
    pub(crate) fn local() -> Self {
        // Even tests that open real settings windows cannot load a personal key.
        Self(None)
    }

    #[cfg(test)]
    pub(crate) fn test(dir: &Path) -> Self {
        Self(Some(dir.to_owned()))
    }

    pub(crate) fn logs(&self) -> Option<PathBuf> {
        let dir = self
            .0
            .as_ref()?
            .join("logs")
            .join(if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            });
        dir.is_dir().then_some(dir)
    }

    pub(crate) fn has_key(&self) -> bool {
        self.0.as_ref().is_some_and(|dir| dir.join(KEY).is_file())
    }

    pub(crate) fn mode(&self) -> Mode {
        let Some(dir) = &self.0 else {
            return Mode::Local;
        };
        match Mode::from_file(&dir.join(CONFIG)) {
            Mode::DeepSeek if !self.has_key() => Mode::Local,
            mode => mode,
        }
    }

    // Only invoked on the network worker, never to populate the settings page.
    pub(crate) fn key(&self) -> Option<Zeroizing<String>> {
        if self.mode() != Mode::DeepSeek {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(self.0.as_ref()?.join(KEY))
            .ok()?
            .take(16 * 1024 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        let plain = credentials::unprotect(&bytes).ok()?;
        let key = std::str::from_utf8(&plain).ok()?;
        valid_key(key).then(|| Zeroizing::new(key.to_owned()))
    }

    pub(crate) fn apply(&self, change: Change) -> Result<()> {
        let dir = self.0.as_deref().context("no local settings directory")?;
        let configured = Mode::from_file(&dir.join(CONFIG));
        let disable = || replace(dir, CONFIG, b"deepseek_enabled = false\n");
        match change {
            Change::Save(key) => {
                ensure!(valid_key(&key), "invalid key format");
                let protected = credentials::protect(&key)?;
                fs::create_dir_all(dir)?;
                // A previous version's enabled flag is not consent to activate
                // a newly entered key. The user must enable cloud separately.
                if configured == Mode::DeepSeek && !self.has_key() {
                    disable()?;
                }
                replace(dir, KEY, &protected)
            }
            Change::Enable(enabled) => {
                ensure!(configured != Mode::InvalidConfig, "invalid config");
                if enabled {
                    ensure!(self.has_key(), "no saved key");
                    replace(dir, CONFIG, b"deepseek_enabled = true\n")
                } else {
                    disable()
                }
            }
            Change::Delete => {
                if configured == Mode::DeepSeek {
                    disable()?;
                }
                fs::remove_file(dir.join(KEY))?;
                Ok(())
            }
        }
    }
}

fn replace(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    // Only ever stage ciphertext or a non-secret flag. A failed replace must
    // preserve the old key and must not remove another writer's temporary file.
    let temp = dir.join(format!(".{name}.{:016x}.tmp", fastrand::u64(..)));
    let mut file = File::create_new(&temp)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    if let Err(error) = result.and_then(|_| fs::rename(&temp, dir.join(name))) {
        let _ = fs::remove_file(temp);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(value: &str) -> Change {
        Change::Save(Zeroizing::new(value.to_owned()))
    }

    #[test]
    fn encrypted_key_and_cloud_consent_are_independent() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let store = Store::test(dir);
        assert!(store.apply(Change::Enable(true)).is_err());
        fs::write(dir.join(CONFIG), "deepseek_enabled = true").unwrap();
        assert_eq!(store.mode(), Mode::Local);
        let test_key = "sk-SyntheticKeyNotARealCredential";
        store.apply(save(test_key)).unwrap();
        assert!(store.has_key());
        assert_eq!(store.mode(), Mode::Local);
        assert!(store.key().is_none());
        let encrypted = fs::read(dir.join(KEY)).unwrap();
        assert!(
            !encrypted
                .windows(test_key.len())
                .any(|w| w == test_key.as_bytes())
        );
        store.apply(Change::Enable(true)).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(CONFIG)).unwrap(),
            "deepseek_enabled = true\n"
        );
        assert_eq!(Store::test(dir).key().unwrap().as_str(), test_key);
        for invalid in [
            "",
            "Bearer invalid",
            "换行",
            "abc\r\n",
            &"x".repeat(MAX_KEY + 1),
        ] {
            assert!(store.apply(save(invalid)).is_err());
        }
        assert_eq!(store.key().unwrap().as_str(), test_key);
        store.apply(save("sk-AnotherSyntheticKey")).unwrap();
        assert_eq!(store.key().unwrap().as_str(), "sk-AnotherSyntheticKey");
        store.apply(Change::Enable(false)).unwrap();
        assert!(store.has_key() && store.key().is_none());
        store.apply(Change::Enable(true)).unwrap();
        store.apply(Change::Delete).unwrap();
        assert!(!store.has_key() && store.key().is_none());
        assert_eq!(Mode::from_file(&dir.join(CONFIG)), Mode::Local);
    }

    #[test]
    fn a_failed_replace_preserves_the_active_key_and_cleans_up_the_temp_file() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let store = Store::test(dir);
        store.apply(save("original-synthetic")).unwrap();
        store.apply(Change::Enable(true)).unwrap();
        let locked = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(dir.join(KEY))
            .unwrap();
        assert!(store.apply(save("not-written")).is_err());
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
        assert_eq!(store.key().unwrap().as_str(), "original-synthetic");
        assert!(store.apply(Change::Delete).is_err());
        assert_eq!(store.mode(), Mode::Local);
        assert!(store.has_key() && store.key().is_none());
        drop(locked);
        store.apply(Change::Delete).unwrap();
    }

    #[test]
    fn unreadable_blob_and_malformed_config_fail_closed() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let store = Store::test(dir);
        store.apply(save("sk-Example")).unwrap();
        store.apply(Change::Enable(true)).unwrap();
        for invalid in [vec![], b"plaintext".to_vec(), vec![1; 16 * 1024 + 1]] {
            fs::write(dir.join(KEY), invalid).unwrap();
            assert!(store.key().is_none());
        }
        fs::write(dir.join(CONFIG), "unknown = true").unwrap();
        assert_eq!(store.mode(), Mode::InvalidConfig);
        assert!(store.apply(Change::Enable(true)).is_err());
        assert_eq!(
            fs::read_to_string(dir.join(CONFIG)).unwrap(),
            "unknown = true"
        );
        assert!(Store::local().apply(save("sk-Example")).is_err());
    }
}
