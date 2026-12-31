// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::sync::Arc;

use anyhow::Result;
use async_channel::{Receiver, Sender};
use image::{RgbaImage, imageops};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem},
};

pub enum Command {
    Hide,
    Toggle,
    Chat { restore: bool },
    NewConversation,
    CancelReminder,
    Settings,
    Memory,
    QuietChanged,
    Quit,
}

pub struct Tray {
    // Dropping the last icon handle removes it from the notification area.
    _icon: TrayIcon,
    quiet: CheckMenuItem,
    cancel_reminder: MenuItem,
    commands: Sender<Command>,
}

impl Tray {
    pub fn install(image: &RgbaImage) -> Result<(Self, Receiver<Command>)> {
        let thumbnail = imageops::resize(image, 32, 32, imageops::FilterType::Triangle);
        let icon = Icon::from_rgba(thumbnail.into_raw(), 32, 32)?;
        let chat = MenuItem::with_id("chat", "聊一聊", true, None);
        let new_conversation = MenuItem::with_id("new", "新对话", true, None);
        let cancel_reminder = MenuItem::with_id("cancel-reminder", "取消提醒", false, None);
        let memory = MenuItem::with_id("memory", "记忆…", true, None);
        let settings = MenuItem::with_id("settings", "设置…", true, None);
        let toggle = MenuItem::with_id("toggle", "显示 / 隐藏", true, None);
        let quiet = CheckMenuItem::with_id("quiet", "勿扰（暂停主动搭话）", true, false, None);
        let quit = MenuItem::with_id("quit", "退出 Sovpet", true, None);
        let menu = Menu::with_items(&[
            &chat,
            &new_conversation,
            &cancel_reminder,
            &memory,
            &settings,
            &toggle,
            &quiet,
            &quit,
        ])?;
        let icon = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("Sovpet · 左键显示 / 隐藏，右键菜单")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;

        // One tray for the lifetime of this process. Wake GPUI only on discrete
        // user actions, never poll the tray or run another GUI event loop.
        let (commands, events) = async_channel::unbounded();
        let menu_sender = commands.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event| {
            let command = match event.id.as_ref() {
                "chat" => Command::Chat { restore: true },
                "new" => Command::NewConversation,
                "cancel-reminder" => Command::CancelReminder,
                "memory" => Command::Memory,
                "settings" => Command::Settings,
                "toggle" => Command::Toggle,
                "quiet" => Command::QuietChanged,
                "quit" => Command::Quit,
                _ => return,
            };
            let _ = menu_sender.try_send(command);
        })));
        let click_sender = commands.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = click_sender.try_send(Command::Toggle);
            }
        }));
        Ok((
            Self {
                _icon: icon,
                quiet,
                cancel_reminder,
                commands,
            },
            events,
        ))
    }

    pub(crate) fn reminder_pending(&self, pending: bool) {
        self.cancel_reminder.set_enabled(pending);
    }

    pub fn quiet(&self) -> bool {
        self.quiet.is_checked()
    }

    pub(crate) fn set_quiet(&self, quiet: bool) {
        self.quiet.set_checked(quiet);
        let _ = self.commands.try_send(Command::QuietChanged);
    }

    pub fn open_chat(&self) {
        let _ = self.commands.try_send(Command::Chat { restore: false });
    }

    pub fn hide_pet(&self) {
        let _ = self.commands.try_send(Command::Hide);
    }

    #[cfg(test)]
    pub(crate) fn command_for_test(&self, command: Command) {
        self.commands.try_send(command).unwrap();
    }

    #[cfg(test)]
    pub(crate) fn quit_for_test(&self) {
        self.commands.try_send(Command::Quit).unwrap();
    }
}
