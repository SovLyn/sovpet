// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
#[macro_use]
mod diagnostics;
#[cfg(windows)]
mod ai;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod memory;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod skin;

#[cfg(windows)]
fn default_skin(exe: &std::path::Path) -> anyhow::Result<skin::Skin> {
    // Only look beside the executable, never in an arbitrary working directory.
    let dir = exe.with_file_name("default-skin");
    if dir.join("skin.toml").try_exists()? {
        skin::Skin::load(&dir)
    } else {
        skin::Skin::embedded()
    }
}

#[cfg(windows)]
fn start_skin(mut args: impl Iterator<Item = std::ffi::OsString>) -> anyhow::Result<skin::Skin> {
    match (args.next(), args.next(), args.next()) {
        (None, None, None) => default_skin(&std::env::current_exe()?),
        (Some(flag), None, None) if flag == "--builtin" => skin::Skin::embedded(),
        (Some(flag), Some(dir), None) if flag == "--skin" && !dir.is_empty() => {
            skin::Skin::load(std::path::Path::new(&dir))
        }
        _ => anyhow::bail!("用法：sovpet.exe [--builtin | --skin <皮肤目录>]"),
    }
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let _logs = diagnostics::start();
    diag!(
        Info,
        "app.start",
        version = env!("CARGO_PKG_VERSION"),
        debug = cfg!(debug_assertions)
    );
    let skin = match start_skin(std::env::args_os().skip(1)) {
        Ok(skin) => skin,
        Err(error) => {
            diag!(
                Error,
                "skin.load_failed",
                code = diagnostics::error_code(&error)
            );
            platform::report_error(&format!("Sovpet 皮肤加载失败：{error:#}"));
            return std::process::ExitCode::FAILURE;
        }
    };
    diag!(
        Debug,
        "skin.ready",
        happy = skin.happy.is_some(),
        drag = skin.drag.is_some(),
        blink = skin.blink.is_some(),
        breathe = skin.breathe
    );
    let mode = ai::Mode::load();
    if mode == ai::Mode::InvalidConfig {
        diag!(Warn, "config.invalid");
    }
    diag!(Info, "config.loaded", cloud = mode == ai::Mode::DeepSeek);
    gpui::Application::new().run(move |cx| {
        if let Err(error) = desktop::open(cx, skin, mode) {
            diag!(
                Error,
                "app.open_failed",
                code = diagnostics::error_code(&error)
            );
            platform::report_error(&format!("Sovpet 启动失败：{error:#}"));
            cx.quit();
        }
    });
    diag!(Info, "app.stop");
    std::process::ExitCode::SUCCESS
}

#[cfg(all(test, windows))]
#[test]
fn portable_default_uses_the_same_validation_as_explicit_skins() {
    let temp = tempfile::tempdir().unwrap();
    let exe = temp.path().join("sovpet.exe");
    let dir = temp.path().join("default-skin");
    assert_eq!(
        default_skin(&exe).unwrap().idle,
        skin::Skin::embedded().unwrap().idle
    );
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("skin.toml"),
        include_bytes!("../assets/snowcap/skin.toml"),
    )
    .unwrap();
    assert!(default_skin(&exe).is_err());
    std::fs::write(
        dir.join("idle.png"),
        include_bytes!("../assets/snowcap/idle.png"),
    )
    .unwrap();
    let local = default_skin(&exe).unwrap();
    assert!(local.happy.is_none());
    assert_eq!(local.idle, skin::Skin::load(&dir).unwrap().idle);
}

#[cfg(all(test, windows))]
#[test]
fn invalid_arguments_do_not_silently_launch_the_default_pet() {
    for args in [
        &["--skin"][..],
        &["--skin", ""],
        &["--skin", "one", "two"],
        &["--builtin", "--skin", "one"],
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
