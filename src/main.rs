// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod platform;

#[cfg(windows)]
fn main() {
    gpui::Application::new().run(|cx| {
        if let Err(error) = desktop::open(cx) {
            platform::report_error(&format!("Sovpet 启动失败：{error:#}"));
            cx.quit();
        }
    });
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The Sovpet desktop prototype currently supports Windows only.");
    std::process::ExitCode::FAILURE
}
