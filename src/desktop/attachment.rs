// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! A single draft attachment. The thumbnail and payload come from the same pixels.

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{App, ObjectFit, RenderImage, Window, canvas, prelude::*, px};
use image::{DynamicImage, ImageEncoder, RgbaImage, codecs::png::PngEncoder};

use crate::platform::chat::Kind;

pub(super) struct Prepared {
    png: Arc<[u8]>,
    thumbnail: RgbaImage,
}

impl Prepared {
    // Run on a worker, outside the input handler and paint path.
    pub(super) fn encode(pixels: RgbaImage) -> Option<Self> {
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(
                &pixels,
                pixels.width(),
                pixels.height(),
                image::ExtendedColorType::Rgba8,
            )
            .ok()?;
        if png.len() > 24 * 1024 * 1024 {
            return None;
        }
        let thumbnail = if pixels.width() > 544 || pixels.height() > 208 {
            DynamicImage::ImageRgba8(pixels)
                .thumbnail(544, 208)
                .into_rgba8()
        } else {
            pixels
        };
        Some(Self {
            png: png.into(),
            thumbnail,
        })
    }
}

#[derive(Default)]
pub(super) enum Attachment {
    #[default]
    Empty,
    Pending,
    Failed,
    Preview {
        image: Arc<RenderImage>,
        png: Arc<[u8]>,
        painted: Rc<Cell<bool>>,
    },
}

impl Attachment {
    pub(super) fn complete(&mut self, result: Result<Option<Prepared>, ()>) {
        if !matches!(self, Self::Pending) {
            return;
        }
        *self = match result {
            Ok(Some(Prepared { png, thumbnail })) => Self::Preview {
                image: super::render_image(thumbnail),
                png,
                painted: Rc::default(),
            },
            Ok(None) => Self::Empty,
            Err(()) => Self::Failed,
        };
    }

    pub(super) fn clear(&mut self, window: Option<&mut Window>, cx: &mut App) {
        if let Self::Preview { image, .. } = std::mem::take(self) {
            cx.drop_image(image, window);
        }
    }

    pub(super) fn has_preview(&self) -> bool {
        matches!(self, Self::Preview { .. })
    }

    pub(super) fn turn(&self, text: Option<&str>) -> Option<Turn> {
        let png = match self {
            Self::Pending => return None,
            Self::Preview { painted, png, .. } if painted.get() => Some(png.clone()),
            Self::Preview { .. } => return None,
            Self::Empty | Self::Failed if text.is_some() => None,
            _ => return None,
        };
        Some(Turn {
            text: text.unwrap_or_default().to_owned(),
            png,
        })
    }

    pub(super) fn thumbnail(&self, kind: Kind) -> impl IntoElement + use<> {
        let Self::Preview { image, painted, .. } = self else {
            unreachable!()
        };
        let image = image.clone();
        let painted = painted.clone();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                // A queued resize, clipped fee notice or failed atlas insertion must
                // not turn Enter into permission to send an unseen attachment.
                let viewport = window.viewport_size();
                let (width, height) = kind.size();
                painted.set(false);
                if viewport.width < px(width as f32 - 1.)
                    || viewport.height < px(height as f32 - 1.)
                {
                    return;
                }
                let fitted = ObjectFit::Contain.get_bounds(bounds, image.size(0));
                painted.set(
                    window
                        .paint_image(fitted, Default::default(), image, 0, false)
                        .is_ok(),
                );
            },
        )
        .size_full()
    }
}

#[derive(Clone)]
pub(super) struct Turn {
    pub text: String,
    pub png: Option<Arc<[u8]>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Prepared {
        Prepared::encode(RgbaImage::from_pixel(
            800,
            400,
            image::Rgba([255, 32, 4, 255]),
        ))
        .unwrap()
    }

    #[test]
    fn preview_and_png_share_content_but_not_dimensions() {
        let prepared = sample();
        let sent = image::load_from_memory(&prepared.png).unwrap().into_rgba8();
        assert_eq!(sent.dimensions(), (800, 400));
        assert_eq!(prepared.thumbnail.dimensions(), (416, 208));
        assert_eq!(sent[(799, 399)], prepared.thumbnail[(415, 207)]);
        assert_eq!(sent[(0, 0)].0, [255, 32, 4, 255]);
    }

    #[test]
    fn only_a_painted_preview_can_send_an_image_with_or_without_text() {
        let mut draft = Attachment::Pending;
        assert!(draft.turn(Some("问题")).is_none());
        draft.complete(Ok(Some(sample())));
        assert!(draft.turn(Some("问题")).is_none());
        assert!(draft.turn(None).is_none());
        let Attachment::Preview { painted, .. } = &draft else {
            panic!()
        };
        painted.set(true);
        let image_only = draft.turn(None).unwrap();
        assert!(image_only.text.is_empty() && image_only.png.is_some());
        let both = draft.turn(Some("问题")).unwrap();
        assert_eq!(both.text, "问题");
        assert_eq!(both.png, image_only.png);
    }

    #[test]
    fn failure_cancellation_and_late_completion_cannot_attach_a_stale_image() {
        for result in [Ok(None), Err(())] {
            let mut draft = Attachment::Pending;
            draft.complete(result);
            draft.complete(Ok(Some(sample())));
            assert!(draft.turn(None).is_none());
            assert!(draft.turn(Some("新消息")).unwrap().png.is_none());
        }
    }
}
