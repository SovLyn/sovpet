// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! A single opt-in text turn. There is no transcript, retry queue or idle runtime.

use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use reqwest::{Client, Request};
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) const INPUT_LIMIT: usize = 2_000;
const ENDPOINT: &str = "https://api.deepseek.com/chat/completions";
const DEFAULT_SYSTEM_PROMPT: &str = "你是住在桌面上的老朋友，说话自然，偶尔吐槽两句，嘴上调侃，心里关心。\
    吐槽处境，不挖苦人。对方难过时收起玩笑，先听，不急着给建议。提问时直接回答。\
    默认只回一两句纯文本，不必每次都抖机灵。\
    别假装看得到屏幕、记得之前的对话或能操作电脑。";
const TIMEOUT: Duration = Duration::from_secs(30);
const RESPONSE_LIMIT: usize = 64 * 1024;
const NETWORK_ERROR: &str = "暂时连不上 DeepSeek。";
const INVALID_REPLY: &str = "没有收到可显示的回复。";
const TIMEOUT_ERROR: &str = "等了太久，这次先到这里。";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Local,
    InvalidConfig,
    DeepSeek,
    #[cfg(test)]
    Loopback(u16),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    deepseek_enabled: bool,
}

impl Mode {
    pub(crate) fn load() -> Self {
        let Some(root) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
            return Self::Local;
        };
        if !root.is_absolute() {
            return Self::Local;
        }
        Self::from_file(&root.join("Sovpet").join("config.toml"))
    }

    fn from_file(path: &Path) -> Self {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Self::Local,
            Err(_) => return Self::InvalidConfig,
        };
        let mut text = String::new();
        if file.take(4097).read_to_string(&mut text).is_err() || text.len() > 4096 {
            return Self::InvalidConfig;
        }
        match toml::from_str::<Config>(text.trim_start_matches('\u{feff}')) {
            Ok(config) if config.deepseek_enabled => Self::DeepSeek,
            Ok(_) => Self::Local,
            Err(_) => Self::InvalidConfig,
        }
    }
}

// The reply view owns the only receiver. Closing it interrupts the HTTP future,
// including while waiting for headers or reading a slow response body.
pub(crate) fn request(message: String) -> Receiver<String> {
    spawn_request(move || {
        if Mode::load() != Mode::DeepSeek {
            return Err("云端配置已变更，请重启桌宠。");
        }
        prepare(
            &message,
            crate::platform::credentials::deepseek_key(),
            client_builder().https_only(true),
        )
    })
}

fn prepare(
    message: &str,
    key: Option<String>,
    builder: reqwest::ClientBuilder,
) -> Result<(Client, Request), &'static str> {
    let key = key.ok_or("请检查 Windows 凭据 Sovpet/DeepSeek。")?;
    let client = builder.build().map_err(|_| NETWORK_ERROR)?;
    let request = build_request(&client, &key, message)?;
    Ok((client, request))
}

fn spawn_request(
    prepare: impl FnOnce() -> Result<(Client, Request), &'static str> + Send + 'static,
) -> Receiver<String> {
    let (tx, rx) = async_channel::bounded(1);
    let _ = std::thread::Builder::new()
        .name("sovpet-chat".into())
        .spawn(move || {
            let result = run(&tx, prepare);
            let _ = tx.try_send(result.unwrap_or_else(String::from));
        });
    rx
}

fn run(
    tx: &Sender<String>,
    prepare: impl FnOnce() -> Result<(Client, Request), &'static str>,
) -> Result<String, &'static str> {
    // A just-dismissed turn may still be winding down on its worker thread.
    static IN_FLIGHT: Mutex<()> = Mutex::new(());
    let _guard = IN_FLIGHT
        .try_lock()
        .map_err(|_| "上一条请求还在结束，请稍后再发。")?;
    if tx.is_closed() {
        return Err("已取消。");
    }
    let (client, request) = prepare()?;
    execute(tx, client, request, TIMEOUT)
}

fn client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .redirect_policy(reqwest::redirect::Policy::none())
        // Do not opt into automatic HTTP/2 stream retries for a billable POST.
        .http1_only()
}

fn build_request(client: &Client, key: &str, message: &str) -> Result<Request, &'static str> {
    if message.trim().is_empty() || message.chars().count() > INPUT_LIMIT {
        return Err("请发送 1 至 2000 字的文字。");
    }
    let body = json!({
        "model": "deepseek-flash",
        "messages": [
            {"role": "system", "content": DEFAULT_SYSTEM_PROMPT},
            {"role": "user", "content": message},
        ],
        "thinking": {"type": "disabled"},
        "stream": false,
        "max_tokens": 256,
    });
    client
        .post(ENDPOINT)
        .bearer_auth(key)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .build()
        .map_err(|_| NETWORK_ERROR)
}

fn execute(
    tx: &Sender<String>,
    client: Client,
    request: Request,
    timeout: Duration,
) -> Result<String, &'static str> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| NETWORK_ERROR)?;
    let result = runtime.block_on(futures_lite::future::or(
        async {
            tx.closed().await;
            Err("已取消。")
        },
        async {
            tokio::time::timeout(timeout, exchange(client, request))
                .await
                .map_err(|_| TIMEOUT_ERROR)?
        },
    ));
    // Don't wait for a blocking DNS lookup after cancellation or timeout.
    runtime.shutdown_background();
    result
}

async fn exchange(client: Client, request: Request) -> Result<String, &'static str> {
    let mut response = client.execute(request).await.map_err(|_| NETWORK_ERROR)?;
    match response.status().as_u16() {
        200 => {}
        401 | 403 => return Err("请检查 DeepSeek 密钥或权限。"),
        402 => return Err("DeepSeek 余额不足。"),
        429 => return Err("请求太频繁，稍后再聊吧。"),
        _ => return Err("DeepSeek 暂时无法回复。"),
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK_ERROR)? {
        if chunk.len() > RESPONSE_LIMIT - body.len() {
            return Err(INVALID_REPLY);
        }
        body.extend_from_slice(&chunk);
    }
    let data: Value = serde_json::from_slice(&body).map_err(|_| INVALID_REPLY)?;
    data["choices"][0]["message"]["content"]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.len() <= 8192 && !text.contains('\0'))
        .map(|text| text.replace("\r\n", "\n"))
        .ok_or(INVALID_REPLY)
}

#[cfg(test)]
pub(crate) mod loopback;
#[cfg(test)]
mod tests;
