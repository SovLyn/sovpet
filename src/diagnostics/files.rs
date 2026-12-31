// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Only the diagnostics worker touches the filesystem. No idle maintenance timer.

#[cfg(test)]
mod tests;

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ};

const MIB: u64 = 1024 * 1024;
const MAX_FILES: usize = 64;

#[derive(Clone, Copy)]
struct Policy {
    name: &'static str,
    days: u64,
    bytes: u64,
}

const DEBUG: Policy = Policy {
    name: "debug",
    days: 3,
    bytes: 16 * MIB,
};
const RELEASE: Policy = Policy {
    name: "release",
    days: 14,
    bytes: 8 * MIB,
};
const CURRENT: Policy = if cfg!(debug_assertions) {
    DEBUG
} else {
    RELEASE
};

pub(super) struct Files {
    root: PathBuf,
    day: u32,
    part: u32,
    size: u64,
    file: Option<File>,
}

impl Files {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            day: 0,
            part: 0,
            size: 0,
            file: None,
        }
    }

    pub(super) fn append(&mut self, day: u32, line: &str) -> io::Result<()> {
        let bytes = line.len() as u64;
        if bytes > MIB {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if self.day != day || self.size + bytes > MIB {
            self.file = None;
        }
        if self.file.is_none() {
            let logs = directory(&directory(&self.root, "Sovpet")?, "logs")?;
            let dir = directory(&logs, CURRENT.name)?;
            let now = SystemTime::now();
            // A Release launch also expires old private Debug files, and vice versa.
            for policy in [DEBUG, RELEASE] {
                let reserve = policy.name == CURRENT.name;
                prune(&logs.join(policy.name), policy, now, reserve);
            }
            let file = loop {
                let name = format!(
                    "sovpet-{day:08}-{:010}-{:06}.log",
                    std::process::id(),
                    self.part
                );
                self.part += 1;
                // Never truncate or append to an existing file. Windows also denies
                // deletion by a second running instance until this handle closes.
                match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .share_mode(FILE_SHARE_READ.0)
                    .open(dir.join(name))
                {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    result => break result?,
                }
            };
            self.file = Some(file);
            self.day = day;
            self.size = 0;
        }
        self.file.as_mut().unwrap().write_all(line.as_bytes())?;
        self.size += bytes;
        Ok(())
    }
}

fn plain_dir(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
}

fn directory(parent: &Path, name: &str) -> io::Result<PathBuf> {
    let path = parent.join(name);
    if let Err(e) = fs::create_dir(&path)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    if !plain_dir(&path) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(path)
}

fn owned(name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix("sovpet-")
        .and_then(|s| s.strip_suffix(".log"))
    else {
        return false;
    };
    let mut parts = stem.split('-');
    [8, 10, 6].into_iter().all(|width| {
        parts
            .next()
            .is_some_and(|s| s.len() == width && s.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none()
}

fn prune(dir: &Path, policy: Policy, now: SystemTime, reserve: bool) {
    if !plain_dir(dir) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files = Vec::new();
    let mut bytes = if reserve { MIB } else { 0 };
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(owned) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        bytes += meta.len();
        files.push((modified, entry.path(), meta.len()));
    }
    files.sort_unstable();
    let mut count = files.len() + usize::from(reserve);
    for (modified, path, size) in files {
        let age = now.duration_since(modified).unwrap_or_default();
        if age < Duration::from_secs(policy.days * 86_400)
            && bytes <= policy.bytes
            && count <= MAX_FILES
        {
            break;
        }
        if fs::remove_file(path).is_ok() {
            count -= 1;
            bytes -= size;
        }
    }
}
