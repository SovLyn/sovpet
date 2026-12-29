// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod skin;

#[cfg(windows)]
fn start_skin(mut args: impl Iterator<Item = std::ffi::OsString>) -> anyhow::Result<skin::Skin> {
    match (args.next(), args.next(), args.next()) {
        (None, None, None) => skin::Skin::embedded(),
        (Some(flag), Some(dir), None) if flag == "--skin" && !dir.is_empty() => {
            skin::Skin::load(std::path::Path::new(&dir))
        }
        _ => anyhow::bail!("用法：sovpet.exe [--skin <皮肤目录>]"),
    }
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let skin = match start_skin(std::env::args_os().skip(1)) {
        Ok(skin) => skin,
        Err(error) => {
            platform::report_error(&format!("Sovpet 皮肤加载失败：{error:#}"));
            return std::process::ExitCode::FAILURE;
        }
    };
    gpui::Application::new().run(move |cx| {
        if let Err(error) = desktop::open(cx, skin) {
            platform::report_error(&format!("Sovpet 启动失败：{error:#}"));
            cx.quit();
        }
    });
    std::process::ExitCode::SUCCESS
}

#[cfg(all(test, windows))]
#[test]
fn invalid_arguments_do_not_silently_launch_the_default_pet() {
    for args in [
        &["--skin"][..],
        &["--skin", ""],
        &["--skin", "one", "two"],
        &["--unknown"],
    ] {
        assert!(start_skin(args.iter().map(std::ffi::OsString::from)).is_err());
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The Sovpet desktop prototype currently supports Windows only.");
    std::process::ExitCode::FAILURE
}
