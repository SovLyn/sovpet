// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! One local skin, decoded and validated before creating the tray or window.

mod package;
#[cfg(test)]
mod tests;

use std::{io::Cursor, path::Path, time::Duration};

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
    animations: Option<Animations>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expressions {
    idle: String,
    happy: Option<String>,
    drag: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Animations {
    breathe: bool,
    blink: Option<BlinkSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlinkSpec {
    // Read the full sequence: deserializing into a tuple can discard trailing paths.
    frames: Vec<String>,
    frame_ms: u64,
    #[serde(default)]
    repeat: bool,
}

pub struct Blink<T> {
    pub half: T,
    pub closed: T,
    pub frame_time: Duration,
}

pub struct Skin {
    pub idle: RgbaImage,
    pub happy: Option<RgbaImage>,
    pub drag: Option<RgbaImage>,
    pub blink: Option<Blink<RgbaImage>>,
    pub breathe: bool,
}

impl Skin {
    pub fn embedded() -> Result<Self> {
        let idle = decode(include_bytes!("../assets/sprout.png"))?;
        let happy = decode(include_bytes!("../assets/sprout-happy.png"))?;
        let drag = decode(include_bytes!("../assets/sprout-drag.png"))?;
        let blink = Blink {
            half: decode(include_bytes!("../assets/sprout-blink-1.png"))?,
            closed: decode(include_bytes!("../assets/sprout-blink-2.png"))?,
            frame_time: Duration::from_millis(60),
        };
        validate_idle(&idle)?;
        validate_frame(&idle, &happy).context("happy")?;
        validate_frame(&idle, &drag).context("drag")?;
        validate_frame(&idle, &blink.half).context("blink-1")?;
        validate_frame(&idle, &blink.closed).context("blink-2")?;
        Ok(Self {
            idle,
            happy: Some(happy),
            drag: Some(drag),
            blink: Some(blink),
            breathe: true,
        })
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
        validate_idle(&idle)?;
        let expression = |path: &str| -> Result<Option<RgbaImage>> {
            let frame = image(path)?;
            if let Some(frame) = &frame {
                validate_frame(&idle, frame)?;
            }
            Ok(frame)
        };
        let optional = |path: Option<String>| match path {
            Some(path) => expression(&path),
            None => Ok(None),
        };
        let happy = optional(manifest.expressions.happy).context("无法加载 happy")?;
        let drag = optional(manifest.expressions.drag).context("无法加载 drag")?;
        let animations = manifest.animations.unwrap_or_default();
        let blink = if let Some(spec) = animations.blink {
            let [down, closed, up] = spec.frames.as_slice() else {
                anyhow::bail!("blink 必须恰好指定三帧");
            };
            ensure!(
                down == up && down != closed,
                "blink 必须为半闭、闭眼、同一张半闭"
            );
            ensure!(
                !spec.repeat && (40..=120).contains(&spec.frame_ms),
                "blink 不可循环，每帧限 40–120 ms"
            );
            // Validate both references even if one optional frame is missing.
            let half = expression(down).context("无法加载 blink 半闭眼")?;
            let closed = expression(closed).context("无法加载 blink 闭眼")?;
            half.zip(closed).map(|(half, closed)| Blink {
                half,
                closed,
                frame_time: Duration::from_millis(spec.frame_ms),
            })
        } else {
            None
        };
        Ok(Self {
            idle,
            happy,
            drag,
            blink,
            breathe: animations.breathe,
        })
    }
}

fn validate_idle(idle: &RgbaImage) -> Result<()> {
    let last = SIDE - 1;
    ensure!(
        [(0, 0), (0, last), (last, 0), (last, last)]
            .into_iter()
            .all(|(x, y)| idle[(x, y)][3] == 0)
            && idle[(SIDE / 2, SIDE / 2)][3] == 255,
        "idle 四角必须完全透明，中心必须完全不透明"
    );
    Ok(())
}

fn validate_frame(idle: &RgbaImage, frame: &RgbaImage) -> Result<()> {
    ensure!(
        idle.pixels().zip(frame.pixels()).all(|(a, b)| a[3] == b[3]),
        "同姿势表情的 alpha 必须与 idle 逐像素相同"
    );
    Ok(())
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
