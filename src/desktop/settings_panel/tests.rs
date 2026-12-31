// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use super::*;
use crate::{ai::Mode, platform::tray::Command, settings::Store};
use anyhow::ensure;
use gpui::Timer;
use model::Prompt;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    UI::WindowsAndMessaging::{
        SendMessageW, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    },
};

#[test]
#[ignore = "opens the real settings window with isolated configuration and synthetic keys"]
fn settings_in_real_windows() {
    let temp = tempfile::tempdir().unwrap();
    let logger = crate::diagnostics::start_in(temp.path().to_owned()).unwrap();
    let store = Store::test(&temp.path().join("Sovpet"));
    let logs = store.clone();
    let outcome = Rc::new(RefCell::new(None));
    let result = outcome.clone();
    gpui::Application::new().run(move |cx| {
        super::super::open(cx, crate::skin::Skin::embedded().unwrap(), Mode::Local).unwrap();
        let pet = cx
            .windows()
            .into_iter()
            .find_map(|w| w.downcast::<Pet>())
            .unwrap();
        cx.spawn(async move |cx| {
            result.replace(Some(exercise(pet, store, cx).await));
            let _ = pet.update(cx, |_, w, _| w.remove_window());
        })
        .detach();
    });
    outcome.take().expect("window closed early").unwrap();
    drop(logger);
    let mut text = String::new();
    for entry in std::fs::read_dir(logs.logs().unwrap()).unwrap() {
        text.push_str(&std::fs::read_to_string(entry.unwrap().path()).unwrap());
    }
    assert!(text.contains("settings.saved"));
    assert!(!text.contains("sk-Replacement") && !text.contains("discard-on-tab"));
    assert!(!text.contains("个性哨兵"));
}

async fn wait(cx: &mut AsyncApp, check: impl Fn(&AsyncApp) -> bool) -> Result<()> {
    let start = Instant::now();
    while !check(cx) {
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "settings state timed out"
        );
        Timer::after(Duration::from_millis(20)).await;
    }
    Ok(())
}

async fn exercise(pet: WindowHandle<Pet>, store: Store, cx: &mut AsyncApp) -> Result<()> {
    wait(cx, |cx| {
        pet.read_with(cx, |p, _| p.motion.unlocked && p.motion.visible)
            .unwrap_or(false)
    })
    .await?;
    let prefs = pet.read_with(cx, |p, _| p.preferences.clone())?;
    prefs.update(cx, |s, _| *s = Preferences::new(store.clone(), Mode::Local))?;
    pet.read_with(cx, |p, _| p.tray.command_for_test(Command::Settings))?;
    wait(cx, |cx| {
        pet.read_with(cx, |p, _| p.settings_panel.is_some())
            .unwrap_or(false)
    })
    .await?;
    let panel = pet.read_with(cx, |p, _| p.settings_panel.unwrap())?;
    Timer::after(Duration::from_millis(120)).await;
    let (hwnd, scale) = panel.update(cx, |s, w, cx| {
        assert!(s.page == Page::Model && !s.enrolling);
        s.switch_cloud(cx);
        assert!(s.key.prompt == Some(Prompt::Enable));
        s.confirm_model(cx);
        assert!(s.enrolling);
        s.switch_cloud(cx);
        assert!(!s.enrolling);
        s.switch_cloud(cx);
        s.confirm_model(cx);
        (crate::platform::hwnd(w).unwrap(), w.scale_factor())
    })?;
    ensure!(!store.has_key() && store.mode() == Mode::Local);
    Timer::after(Duration::from_millis(90)).await;
    // Click inside the rendered API Key field, using client coordinates.
    let field = LPARAM(((142. * scale) as isize) << 16 | (120. * scale) as isize);
    for msg in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
        unsafe {
            SendMessageW(
                hwnd,
                msg,
                Some(WPARAM(usize::from(msg == WM_LBUTTONDOWN))),
                Some(field),
            );
        }
    }
    Timer::after(Duration::from_millis(60)).await;
    ensure!(
        panel.update(cx, |s, w, _| s.key.focus.is_focused(w))?,
        "key field did not receive focus"
    );
    // Only this test window receives synthetic keys. No global input or clipboard.
    for (key, scan) in [
        (b'T', 0x14),
        (b'E', 0x12),
        (b'S', 0x1f),
        (b'X', 0x2d),
        (8, 0x0e),
        (b'T', 0x14),
        (13, 0x1c),
    ] {
        unsafe {
            SendMessageW(
                hwnd,
                WM_KEYDOWN,
                Some(WPARAM(key as usize)),
                Some(LPARAM((scan << 16) | 1)),
            );
        }
    }
    let idle = |cx: &AsyncApp| prefs.read_with(cx, |s, _| !s.busy).unwrap_or(false);
    wait(cx, idle).await?;
    ensure!(store.has_key() && store.mode() == Mode::DeepSeek);
    panel.update(cx, |s, _, cx| s.switch_cloud(cx))?;
    wait(cx, idle).await?;
    ensure!(store.mode() == Mode::Local);
    panel.update(cx, |s, _, cx| {
        s.switch_cloud(cx);
        assert!(s.key.prompt == Some(Prompt::Enable));
        s.confirm_model(cx);
        assert!(!s.enrolling);
    })?;
    wait(cx, idle).await?;
    ensure!(pet.read_with(cx, |p, cx| p.mode(cx))? == Mode::DeepSeek);
    ensure!(store.key().unwrap().as_str() == "test");
    panel.update(cx, |s, _, cx| {
        s.key.insert("discard-on-tab");
        s.switch(Page::Privacy, cx);
        s.switch(Page::Model, cx);
        s.save_key(cx);
        assert!(s.key.prompt.is_none());
        s.key.insert("sk-Replacement");
        s.save_key(cx);
        assert!(s.key.prompt == Some(Prompt::Replace));
        s.confirm_model(cx);
    })?;
    wait(cx, idle).await?;
    ensure!(store.key().unwrap().as_str() == "sk-Replacement");
    panel.update(cx, |s, _, cx| {
        s.key.prompt = Some(Prompt::Delete);
        s.confirm_model(cx);
    })?;
    wait(cx, idle).await?;
    ensure!(!store.has_key() && pet.read_with(cx, |p, cx| p.mode(cx))? == Mode::Local);
    panel.update(cx, |s, w, cx| {
        s.switch(Page::Persona, cx);
        s.edit_persona(false, w, cx);
    })?;
    Timer::after(Duration::from_millis(100)).await;
    panel.update(cx, |s, w, cx| {
        use gpui::EntityInputHandler;
        let input = s.persona_editor.as_ref().unwrap();
        input.update(cx, |editor, cx| {
            editor.replace_text_in_range(
                Some(0..crate::ai::DEFAULT_PERSONA.encode_utf16().count()),
                "个性哨兵\n说短句",
                w,
                cx,
            )
        });
        s.save_persona(cx);
    })?;
    wait(cx, idle).await?;
    ensure!(store.persona().text() == Some("个性哨兵\n说短句"));
    ensure!(prefs.read_with(cx, |p, _| p.persona.text() == Some("个性哨兵\n说短句"))?);
    panel.update(cx, |s, w, cx| {
        s.edit_persona(true, w, cx);
        assert!(store.persona().text().is_some());
        s.save_persona(cx);
    })?;
    wait(cx, idle).await?;
    ensure!(store.persona().text().is_none() && store.mode() == Mode::Local);
    panel.update(cx, |s, _, cx| {
        s.switch(Page::General, cx);
        s.toggle_quiet(cx);
    })?;
    wait(cx, |cx| {
        prefs.read_with(cx, |s, _| s.quiet).unwrap_or(false)
    })
    .await?;
    panel.update(cx, |s, _, cx| s.switch(Page::Privacy, cx))?;
    Timer::after(Duration::from_millis(80)).await;
    pet.read_with(cx, |p, _| p.tray.command_for_test(Command::Memory))?;
    wait(cx, |cx| {
        panel
            .read_with(cx, |s, _| s.page == Page::Memory)
            .unwrap_or(false)
    })
    .await?;
    ensure!(pet.read_with(cx, |p, _| p.settings_panel == Some(panel))?);
    super::super::set_pet_visible(pet, cx, false)?;
    ensure!(pet.read_with(cx, |p, _| p.settings_panel.is_none())?);
    Ok(())
}
