// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! One local skin, decoded and validated before creating the tray or window.

mod package;
#[cfg(test)]
mod tests;

use std::{io::Cursor, path::Path};

use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use serde::Deserialize;

use package::Package;

const SIDE: u32 = 384;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    id: String,
    name: String,
    expressions: Expressions,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expressions {
    idle: String,
    happy: Option<String>,
}

pub struct Skin {
    pub idle: RgbaImage,
    pub happy: Option<RgbaImage>,
}

impl Skin {
    pub fn embedded() -> Result<Self> {
        let idle = decode(include_bytes!("../assets/sprout.png"))?;
        let happy = decode(include_bytes!("../assets/sprout-happy.png"))?;
        Self::new(idle, Some(happy))
    }

    pub fn load(root: &Path) -> Result<Self> {
        let package = Package::open(root)?;
        let manifest: Manifest = toml::from_str(&package.manifest()?)
            .map_err(|e| anyhow::anyhow!("skin.toml 格式错误：{}", e.message()))?;
        ensure!(manifest.schema_version == 1, "仅支持 schema_version = 1");
        ensure!(
            !manifest.id.trim().is_empty() && !manifest.name.trim().is_empty(),
            "皮肤 id 和 name 不能为空"
        );

        let image = |path: &str| -> Result<Option<RgbaImage>> {
            package.image(path)?.as_deref().map(decode).transpose()
        };
        let idle = image(&manifest.expressions.idle)
            .context("无法加载 idle")?
            .context("缺少 idle 待机图")?;
        let happy = match manifest.expressions.happy {
            Some(path) => image(&path).context("无法加载 happy")?,
            None => None,
        };
        Self::new(idle, happy)
    }

    fn new(idle: RgbaImage, happy: Option<RgbaImage>) -> Result<Self> {
        let last = SIDE - 1;
        ensure!(
            [(0, 0), (0, last), (last, 0), (last, last)]
                .into_iter()
                .all(|(x, y)| idle[(x, y)][3] == 0)
                && idle[(SIDE / 2, SIDE / 2)][3] == 255,
            "idle 四角必须完全透明，中心必须完全不透明"
        );
        if let Some(frame) = &happy {
            ensure!(
                idle.pixels().zip(frame.pixels()).all(|(a, b)| a[3] == b[3]),
                "happy 的 alpha 必须与 idle 逐像素相同"
            );
        }
        Ok(Self { idle, happy })
    }
}

fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    // Bound decoder scratch space separately from the fixed-size output buffer.
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: 2 * 1024 * 1024,
        },
    );
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.ignore_checksums(false);
    let header = decoder.read_header_info()?;
    ensure!(
        header.size() == (SIDE, SIDE)
            && header.color_type == png::ColorType::Rgba
            && header.bit_depth == png::BitDepth::Eight,
        "图片必须为 {SIDE} × {SIDE} 的 RGBA8 PNG"
    );
    let mut reader = decoder.read_info()?;
    ensure!(reader.info().animation_control.is_none(), "不支持 APNG");
    let mut pixels = RgbaImage::new(SIDE, SIDE);
    reader.next_frame(&mut pixels)?;
    reader.finish()?;
    Ok(pixels)
}
