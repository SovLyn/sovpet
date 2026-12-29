// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
};

use anyhow::{Context, Result, ensure};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub(super) struct Package(PathBuf);

impl Package {
    pub(super) fn open(root: &Path) -> Result<Self> {
        if let Some(Component::Prefix(prefix)) = root.components().next() {
            ensure!(
                matches!(prefix.kind(), Prefix::Disk(_)),
                "请指定本地皮肤目录"
            );
        }
        let root = root.canonicalize().context("找不到皮肤目录")?;
        ensure!(
            matches!(root.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_) | Prefix::Disk(_)))
                && root.is_dir(),
            "请指定本地皮肤目录"
        );
        Ok(Self(root))
    }

    pub(super) fn manifest(&self) -> Result<String> {
        let bytes = self
            .read("skin.toml", 16 * 1024)?
            .context("缺少 skin.toml")?;
        String::from_utf8(bytes).context("skin.toml 必须使用 UTF-8")
    }

    pub(super) fn image(&self, path: &str) -> Result<Option<Vec<u8>>> {
        // Validate the entire reference before treating a missing parent as optional.
        ensure!(
            Path::new(path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                && path.split('/').all(valid_component),
            "需要包内相对 PNG 路径（使用 / 分隔）"
        );
        self.read(path, 1024 * 1024)
    }

    fn read(&self, relative: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let mut path = self.0.clone();
        let mut parts = relative.split('/').peekable();
        while let Some(part) = parts.next() {
            path.push(part);
            // Don't follow even a directory junction to inspect its target.
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e).context("无法检查皮肤资源"),
            };
            ensure!(
                metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
                "皮肤包内不能使用链接或重解析点"
            );
            if parts.peek().is_some() {
                ensure!(metadata.is_dir(), "皮肤资源的父路径不是目录");
            } else {
                ensure!(metadata.is_file(), "皮肤资源必须是普通文件");
            }
        }
        let file = File::open(path).context("无法打开皮肤资源")?;
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= limit, "皮肤资源超过 {limit} 字节");
        Ok(Some(bytes))
    }
}

fn valid_component(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    // Windows reserves these names even with an extension, e.g. NUL.png.
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    })
}
