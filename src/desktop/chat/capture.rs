// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Screen selection is separate from sending. The original composer owns the draft.

use std::time::Duration;

use anyhow::Result;
use gpui::{AsyncApp, Timer, WindowHandle};
use image::RgbaImage;

use super::{Composer, Mode, Pane, Pet};
use crate::{
    desktop::attachment::Prepared,
    platform::{
        self,
        capture::{Picker, Selection},
    },
};

fn current(pet: &Pet, source: WindowHandle<Composer>, cx: &gpui::App) -> Option<Pane> {
    pet.pane.filter(|pane| {
        pane.window == source.into()
            && pane.kind.is_composer()
            && pet.mode(cx) == Mode::DeepSeek
            && pet.motion.visible
            && pet.motion.unlocked
    })
}

pub(super) async fn run(pet: WindowHandle<Pet>, source: WindowHandle<Composer>, cx: &mut AsyncApp) {
    // Never reach the real selector from a loopback test, including on a machine
    // with a real account configured. Use distinct pixels to detect stale retakes.
    #[cfg(test)]
    if matches!(
        pet.read_with(cx, |pet, cx| pet.mode(cx)),
        Ok(Mode::Loopback(_))
    ) {
        use std::sync::atomic::{AtomicU8, Ordering};
        static INDEX: AtomicU8 = AtomicU8::new(1);
        let red = INDEX.fetch_add(1, Ordering::Relaxed);
        let pixels = RgbaImage::from_pixel(32, 16, image::Rgba([red, 90, 175, 255]));
        preview(source, Ok(Some(pixels)), cx).await;
        return;
    }
    if !source
        .update(cx, |_, window, _| platform::chat::is_foreground(window))
        .unwrap_or(false)
        || !pet
            .read_with(cx, |pet, cx| {
                current(pet, source, cx).is_some() && pet.picker.is_none()
            })
            .unwrap_or(false)
    {
        let _ = source.update(cx, |input, _, cx| input.captured(Ok(None), cx));
        return;
    }
    let choice = select(pet, source, cx).await;
    // A lock, hide, display change or window close may have destroyed the picker.
    // Never consume the next composer's picker or reopen the old composer.
    let Ok(Some((visible, pane, picker))) = pet.update(cx, |pet, _, cx| {
        if pet.picker.is_some() && pet.pane.is_some_and(|p| p.window != source.into()) {
            return None;
        }
        let picker = pet.picker.take();
        pet.reset_motion(cx);
        Some((pet.motion.visible, current(pet, source, cx), picker))
    }) else {
        return;
    };
    // Copy immediately while the selector is still foreground. Only encoding is queued.
    let result = match (choice, &picker) {
        (Ok(Some(area)), Some(picker))
            if pane.is_some() && source.read_with(cx, |_, _| ()).is_ok() =>
        {
            picker.capture(area).map(Some)
        }
        (Err(error), _) => Err(error),
        _ => Ok(None),
    };
    if let Err(error) = platform::sync_display(pet.into(), cx, visible) {
        diag!(
            Warn,
            "capture.restore_failed",
            code = crate::diagnostics::error_code(&error)
        );
    }
    let Some(pane) = pane else { return };
    let focus = picker.as_ref().is_some_and(Picker::is_active);
    if let Err(error) = pane.reveal(pet.into(), cx, focus) {
        diag!(
            Warn,
            "capture.reveal_failed",
            code = crate::diagnostics::error_code(&error)
        );
        let _ = source.update(cx, |_, window, _| window.remove_window());
        return;
    }
    drop(picker);
    preview(source, result, cx).await;
}

async fn preview(
    source: WindowHandle<Composer>,
    result: Result<Option<RgbaImage>>,
    cx: &mut AsyncApp,
) {
    let prepared = match result {
        Ok(Some(pixels)) => {
            diag!(Debug, "capture.encode");
            cx.background_executor()
                .spawn(async move { Prepared::encode(pixels).map(Some).ok_or(()) })
                .await
        }
        Ok(None) => Ok(None),
        Err(error) => {
            diag!(
                Warn,
                "capture.selection_failed",
                code = crate::diagnostics::error_code(&error)
            );
            Err(())
        }
    };
    let _ = source.update(cx, |input, window, cx| {
        let result = if prepared.is_err()
            || platform::chat::is_foreground(window)
            || (cfg!(test) && window.is_window_active())
        {
            prepared
        } else {
            Ok(None)
        };
        input.captured(result, cx);
    });
}

async fn select(
    pet: WindowHandle<Pet>,
    source: WindowHandle<Composer>,
    cx: &mut AsyncApp,
) -> Result<Option<Selection>> {
    let (picker, result) = Picker::open()?;
    platform::set_visible(source.into(), cx, false)?;
    platform::set_visible(pet.into(), cx, false)?;
    pet.update(cx, |pet, _, _| {
        pet.timer = None;
        pet.picker = Some(picker);
    })?;
    Ok(futures_lite::future::or(
        async {
            Timer::after(Duration::from_secs(60)).await;
            diag!(Debug, "capture.timeout");
            None
        },
        async { result.recv().await.ok().flatten() },
    )
    .await)
}
