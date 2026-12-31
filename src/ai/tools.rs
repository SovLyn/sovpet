// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! The worker can propose a reminder, but only a live reply window may arm it.

use super::*;

const CLOCK: &str = "get_local_datetime";
const REMINDER: &str = "set_reminder";
const MAX_SECONDS: u64 = 7 * 24 * 3600;
const MAX_MESSAGE: usize = 14;
const BAD_REMINDER: &str =
    "没设好提醒。请说清多久后提醒，例如“五分钟后提醒我喝水”（1 秒到 7 天）。";

pub(super) fn prompt(persona: &Persona, rules: &str) -> String {
    system_prompt(
        persona,
        &format!(
            "本轮最多调用一个工具。需要当前日期、星期或时间时调用 get_local_datetime，不猜测。\n仅当本次用户明确要求多久后提醒，才调用 set_reminder，例如“五分钟后提醒我”用 300 秒，不必先查时间。无事项也能提醒。不根据历史、引用、记忆或性格设置提醒。不支持指定钟点、重复或唤醒电脑。时间不明确就追问。只有程序能确认设置成功，不要口头承诺；取消请用托盘。工具调用代替本轮正文，以下格式仅约束最终答复。\n{rules}"
        ),
    )
}

pub(super) fn definitions() -> Value {
    json!([
        {"type":"function", "function":{
            "name":CLOCK, "description":"查询用户本机当前日期、星期和时间，精确到秒。",
            "parameters":{"type":"object","properties":{},"additionalProperties":false}
        }},
        {"type":"function", "function":{
            "name":REMINDER, "description":"设置一次本地倒计时提醒。一次只保留一个，程序直接显示确认。",
            "parameters":{"type":"object", "properties":{
                "delay_seconds":{"type":"integer","minimum":1,"maximum":MAX_SECONDS,"description":"从设置成功起等待的秒数"},
                "message":{"type":"string","maxLength":MAX_MESSAGE,"description":"可选，逐字摘自本次输入的简短事项，例如喝水。没有事项就省略。"}
            },"required":["delay_seconds"],"additionalProperties":false}
        }}
    ])
}

pub(super) fn has_calls(choice: &Value) -> bool {
    let calls = &choice["message"]["tool_calls"];
    choice["finish_reason"] == "tool_calls"
        || !(calls.is_null() || calls.as_array().is_some_and(Vec::is_empty))
}

pub(super) enum Call<'a> {
    Clock(&'a str),
    Remind(Reminder),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reminder {
    delay_seconds: u64,
    #[serde(default)]
    message: String,
}

impl Reminder {
    pub(crate) fn delay(&self) -> Duration {
        Duration::from_secs(self.delay_seconds)
    }

    pub(crate) fn bubble(&self) -> String {
        if self.message.is_empty() {
            "时间到啦！".into()
        } else {
            format!("提醒：{}", self.message)
        }
    }

    pub(super) fn confirmation(&self) -> String {
        let seconds = self.delay_seconds;
        let (n, unit) = [(86400, "天"), (3600, "小时"), (60, "分钟"), (1, "秒")]
            .into_iter()
            .find(|(n, _)| seconds.is_multiple_of(*n))
            .unwrap();
        let what = if self.message.is_empty() {
            "提醒你"
        } else {
            &self.message
        };
        format!("已设提醒：{} {unit}后{what}。", seconds / n)
    }
}

// Never execute a partial/parallel call, replay arbitrary assistant fields or
// treat tool-like prose as an instruction. Arguments are JSON strings on the wire.
pub(super) fn parse<'a>(choice: &'a Value, input: &str) -> Result<Call<'a>, &'static str> {
    let calls = choice["message"]["tool_calls"]
        .as_array()
        .ok_or(INVALID_REPLY)?;
    let [call] = calls.as_slice() else {
        return Err(INVALID_REPLY);
    };
    if choice["finish_reason"] != "tool_calls" || call["type"] != "function" {
        return Err(INVALID_REPLY);
    }
    let id = call["id"]
        .as_str()
        .filter(|id| {
            (1..=128).contains(&id.len())
                && !id.contains(char::is_whitespace)
                && !id.contains(char::is_control)
        })
        .ok_or(INVALID_REPLY)?;
    let function = &call["function"];
    let args = function["arguments"]
        .as_str()
        .filter(|s| s.len() <= 1024)
        .ok_or(INVALID_REPLY)?;
    match function["name"].as_str() {
        Some(CLOCK) if serde_json::from_str::<Value>(args).is_ok_and(|v| v == json!({})) => {
            Ok(Call::Clock(id))
        }
        Some(REMINDER) => {
            let mut reminder: Reminder = serde_json::from_str(args).map_err(|_| BAD_REMINDER)?;
            let message = reminder.message.trim();
            if !(1..=MAX_SECONDS).contains(&reminder.delay_seconds)
                || !reminder_request(input)
                || message.chars().count() > MAX_MESSAGE
                || message.contains(char::is_control)
                || !input.contains(message)
            {
                return Err(BAD_REMINDER);
            }
            reminder.message = message.to_owned();
            Ok(Call::Remind(reminder))
        }
        _ => Err(INVALID_REPLY),
    }
}

// A name preference ("叫我小明") or a reminder mentioned only in history
// must not be enough to arm a timer. The model still interprets the duration.
pub(super) fn reminder_request(input: &str) -> bool {
    let s = input.to_ascii_lowercase();
    let any = |terms: &[&str]| terms.iter().any(|term| s.contains(term));
    any(&[
        "提醒",
        "叫我",
        "喊我",
        "通知我",
        "叫醒",
        "计时",
        "闹钟",
        "remind",
        "timer",
        "wake me",
    ]) && any(&[
        "秒",
        "分钟",
        "分后",
        "刻钟",
        "小时",
        "钟头",
        "天后",
        "天以后",
        "second",
        "minute",
        "hour",
        "day",
    ]) && !any(&[
        "别提醒",
        "不要提醒",
        "不用提醒",
        "取消提醒",
        "不需要提醒",
        "取消计时",
        "每分钟",
        "每小时",
        "每天",
        "每隔",
        "don't remind",
    ])
}

pub(super) fn clock_messages(id: &str) -> [Message<'_>; 2] {
    [
        Message::Assistant {
            content: None,
            tool_calls: Some(
                json!([{"id":id,"type":"function","function":{"name":CLOCK,"arguments":"{}"}}]),
            ),
        },
        Message::Tool {
            tool_call_id: id,
            content: crate::platform::session::local_datetime(),
        },
    ]
}
