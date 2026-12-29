// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use gpui::{AsyncApp, Timer, WindowHandle};

use super::Pet;

pub(super) async fn observe_lock_cycle(handle: WindowHandle<Pet>, cx: &AsyncApp) -> Result<()> {
    // Locking cancels the timer without notifying the view, so sample independently of redraws.
    let start = Instant::now();
    let running = (true, true, true);
    let paused = (true, false, false);
    for (expected, missing) in [
        (running, "桌宠未在可见且解锁时启动计时器"),
        (paused, "未观察到锁屏后计时器暂停"),
        (running, "未观察到解锁后计时器恢复"),
    ] {
        if expected == paused {
            eprintln!("桌宠已就绪。请手动按 Win+L，等待几秒后解锁（总限时 90 秒）。");
        }
        loop {
            ensure!(
                start.elapsed() < Duration::from_secs(90),
                "验证超时：{missing}"
            );
            let state = handle.read_with(cx, |pet, _| {
                (pet.motion.visible, pet.motion.unlocked, pet.timer.is_some())
            })?;
            if state == expected {
                eprintln!(
                    "实测状态：可见={}，已解锁={}，计时器运行={}",
                    state.0, state.1, state.2
                );
                break;
            }
            Timer::after(Duration::from_millis(200)).await;
        }
    }
    Ok(())
}
