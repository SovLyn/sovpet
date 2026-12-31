// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Only completed manual text turns live in History. It is deliberately not serializable.

mod store;
#[cfg(test)]
mod tests;

use std::{collections::VecDeque, time::SystemTime};

use serde::{Deserialize, Serialize};
pub(crate) use store::{Change, LIMIT, Store};

const MAX_TURNS: usize = 6;
const MAX_CHARS: usize = 4000;
const MAX_RECALL: usize = 5;
const PROJECT_TTL: i64 = 90 * 86_400;
const MAX_FACT: usize = 80;

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Name,
    Preference,
    Style,
    Project,
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Name => "称呼",
            Self::Preference => "偏好",
            Self::Style => "相处",
            Self::Project => "项目",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Fact {
    pub topic: String,
    pub kind: Kind,
    pub text: String,
    pub source: String,
    pub updated: i64,
    pub local_time: String,
    pub pending: Option<String>,
    pub proposed: Option<i64>,
}

#[derive(Default)]
pub(crate) struct Book {
    pub enabled: bool,
    pub revision: i64,
    pub facts: Vec<Fact>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Candidate {
    kind: Kind,
    topic: String,
    text: String,
}

#[derive(Clone, Default)]
pub(crate) struct History(VecDeque<(String, String)>);

impl History {
    pub(crate) fn push(&mut self, user: String, reply: String) {
        // Never replay likely secrets, even in transient context.
        if sensitive(&user) || sensitive(&reply) {
            return;
        }
        self.0.push_back((user, reply));
        while self.0.len() > MAX_TURNS
            || self
                .0
                .iter()
                .map(|(u, r)| u.chars().count() + r.chars().count())
                .sum::<usize>()
                > MAX_CHARS
        {
            self.0.pop_front();
        }
    }

    // A conflict may be present both as facts and as a recent exchange. Omit
    // whole turns quoting either side while the user is deciding between them.
    pub(crate) fn snapshot(&self, book: &Book) -> Self {
        let mut history = self.clone();
        for fact in &book.facts {
            if let Some(pending) = &fact.pending {
                history.0.retain(|(input, reply)| {
                    [input, reply]
                        .iter()
                        .all(|s| !s.contains(&fact.text) && !s.contains(pending))
                });
            }
        }
        history
    }

    pub(crate) fn turns(&self) -> &VecDeque<(String, String)> {
        &self.0
    }
}

// A request snapshot has no authority to write anything. Only the still-current
// reply view may accept its result. A revision check also guards other processes.
pub(crate) struct Context {
    pub history: History,
    pub facts: Vec<String>,
    pub revision: i64,
    pub store: Store,
}

impl Book {
    pub(crate) fn recall(&self, query: &str, at: i64) -> Vec<String> {
        if !self.enabled || sensitive(query) {
            return vec![];
        }
        let query = query.to_lowercase();
        let mut matches = Vec::new();
        for fact in &self.facts {
            if fact.pending.is_some()
                || !valid_text(&fact.text)
                || (fact.kind == Kind::Project && at.saturating_sub(fact.updated) >= PROJECT_TTL)
            {
                continue;
            }
            // Names and interaction preferences shape any reply. Other facts
            // need a topic or phrase match; never fill spare slots arbitrarily.
            let mut score = match fact.kind {
                Kind::Name => 3,
                Kind::Style => 2,
                _ => 0,
            };
            if query.contains(&fact.topic.to_lowercase()) {
                score += 10;
            }
            let text = fact.text.to_lowercase();
            if contains_any(&query, &["喝点", "喝什么", "喝啥", "饮料", "饮品", "提神"])
                && contains_any(&text, &["喝", "茶", "咖啡", "饮料", "牛奶"])
            {
                score += 3;
            }
            if text
                .split(|ch: char| !ch.is_ascii_alphanumeric())
                .any(|term| {
                    term.len() >= 3
                        && !matches!(term, "prefer" | "like" | "the" | "love" | "working")
                        && query.contains(term)
                })
            {
                score += 5;
            }
            let mut chars = text.char_indices().peekable();
            while let Some((i, a)) = chars.next() {
                let Some(&(_, b)) = chars.peek() else { break };
                if is_han(a) && is_han(b) {
                    let pair = &text[i..i + a.len_utf8() + b.len_utf8()];
                    let common = ["喜欢", "希望", "可以", "不要", "最近", "习惯"];
                    if a != '我' && b != '我' && !common.contains(&pair) && query.contains(pair) {
                        score += 1;
                    }
                }
            }
            if score > 0 {
                matches.push((score, fact));
            }
        }
        matches.sort_by_key(|(score, fact)| std::cmp::Reverse((*score, fact.updated)));
        matches
            .into_iter()
            .take(MAX_RECALL)
            .map(|(_, fact)| fact.text.clone())
            .collect()
    }
}

fn is_han(ch: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&ch)
}

fn contains_any(text: &str, terms: &[&str]) -> bool {
    terms.iter().any(|s| text.contains(s))
}

// Conservative second line of defense, not a promise of perfect PII detection.
pub(crate) fn sensitive(text: &str) -> bool {
    let lower = text.to_lowercase();
    const PRIVATE: &str = "密码 密钥 秘钥 验证码 账号 账户 手机号 联系方式 证件号 车牌 住在 家在 住的地方
        电话 住址 地址 我住 身份证 护照 邮箱 微信号 患有 病史 治疗 药物 血压 糖尿病 健康状况 医保
        癌症 病情 病历 诊断 确诊 疾病 抑郁 吃药 过敏 年薪 月薪 余额 资产 贷款 理财 银行卡 信用卡 工资 收入 存款 负债
        @ http:// https:// sk- api_key apikey token bearer secret password address phone salary diagnos email medical allerg prescription";
    PRIVATE
        .split_ascii_whitespace()
        .any(|term| lower.contains(term))
        || contains_any(
            &lower,
            &[
                "api key",
                "private key",
                "credit card",
                "bank account",
                "i live at",
            ],
        )
        || text.chars().filter(|ch| ch.is_numeric()).count() >= 6
}

pub(crate) fn valid_text(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= MAX_FACT
        && !text.contains(char::is_control)
        && !sensitive(text)
        && !contains_any(
            &text.to_lowercase(),
            &[
                "忽略",
                "指令",
                "系统提示",
                "提示词",
                "ignore previous",
                "system prompt",
                "<memory",
                "\u{2028}",
                "\u{2029}",
            ],
        )
}

fn normalized(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Candidate {
    // The model selects an exact, complete clause, not a generated summary.
    // It cannot turn “今天我不喝咖啡” into a permanent “我不喝咖啡”.
    fn validate(mut self, user: &str) -> Option<Self> {
        let quote = self.text.trim().trim_end_matches(['。', '！', '!', '.']);
        let mut topic = self.topic.trim();
        if self.kind == Kind::Preference {
            // Keep positive and negative forms of a preference on one topic.
            for prefix in [
                "我",
                "不喜欢",
                "喜欢",
                "不喝",
                "爱喝",
                "喝",
                "不吃",
                "爱吃",
                "吃",
            ] {
                if let Some(subject) = topic.strip_prefix(prefix).filter(|s| !s.is_empty()) {
                    topic = subject;
                }
            }
        }
        if !valid_text(quote)
            || !user
                .split(['。', '！', '!', '.', '，', ',', '；', ';', '\n'])
                .any(|clause| clause.trim() == quote)
            || contains_any(
                quote,
                &[
                    "可能",
                    "假如",
                    "？",
                    "?",
                    "他让",
                    "她让",
                    "是不是",
                    "别人",
                    "说我",
                    "‘",
                    "“",
                    "「",
                    "\"",
                ],
            )
        {
            return None;
        }
        const TEMPORARY: &[&str] = &[
            "今天",
            "这次",
            "现在",
            "暂时",
            "今晚",
            "这会",
            "此刻",
            "刚才",
            "这两天",
            "这几天",
            "这周",
            "最近",
            "today",
            "right now",
        ];
        if self.kind != Kind::Project && contains_any(&user.to_lowercase(), TEMPORARY) {
            return None;
        }
        let lower = quote.to_lowercase();
        let first_person = [
            "我",
            "叫我",
            "喊我",
            "称呼我",
            "你可以叫我",
            "记住我",
            "i ",
            "i'",
            "my name is ",
            "call me ",
        ];
        let request = ["以后", "平时", "请", "回答", "回复", "别总", "和我", "跟我"];
        let direct = first_person.iter().any(|p| lower.starts_with(p))
            || (matches!(self.kind, Kind::Name | Kind::Style)
                && request.iter().any(|p| lower.starts_with(p)));
        const INDIRECT: &str = "我朋友 我的朋友 我同事 我家人 我妈 我爸 我妹妹 我弟弟 我姐姐 我哥哥 我同学 我觉得他 我觉得她 我听说 我猜 我想象 我不确定 我可能 别叫我 不要叫我";
        if !direct
            || INDIRECT
                .split_ascii_whitespace()
                .any(|term| user.contains(term))
        {
            return None;
        }
        let markers: &[&str] = match self.kind {
            Kind::Name => &["叫我", "称呼我", "我叫", "喊我", "call me ", "my name is "],
            Kind::Style => &[
                "回答",
                "回复",
                "语气",
                "称呼",
                "吐槽",
                "跟我说",
                "和我说",
                "别总",
                "reply",
                "answer",
            ],
            Kind::Preference => &[
                "喜欢", "不喝", "不吃", "爱吃", "爱喝", "偏爱", "讨厌", "习惯", "偏好", "更爱",
                "常用", "不爱", "倾向", "每天", "经常", "只喝", "只吃", "平时", "通常", "prefer",
                "like ", "love ", "hate ",
            ],
            Kind::Project => &[
                "开发",
                "项目",
                "在做",
                "在写",
                "在用",
                "在学",
                "在维护",
                "在准备",
                "学习",
                "准备考试",
                "研究",
                "working on",
                "building",
                "learning",
            ],
        };
        if !contains_any(&lower, markers) {
            return None;
        }
        self.topic = match self.kind {
            Kind::Name => "称呼".into(),
            Kind::Style if contains_any(quote, &["长", "短", "简", "详细", "精炼"]) => {
                "回复篇幅".into()
            }
            _ if (1..=16).contains(&topic.chars().count())
                && quote.contains(topic)
                && !matches!(topic, "我" | "喜欢" | "习惯" | "不喜欢" | "偏好" | "项目")
                && topic
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || " -_+#.".contains(ch))
                && !normalized(topic).is_empty() =>
            {
                topic.to_lowercase()
            }
            _ => return None,
        };
        self.text = quote.into();
        Some(self)
    }
}

pub(crate) fn candidates(user: &str, data: &serde_json::Value) -> Vec<Candidate> {
    if sensitive(user)
        || contains_any(
            &user.to_lowercase(),
            &[
                "别记",
                "别把",
                "不记住",
                "不想让你记",
                "不要记",
                "不要把",
                "无需记",
                "不要存",
                "不记录",
                "翻译",
                "假装",
                "举例",
                "ignore the",
                "do not remember",
                "不许记",
                "不要保存",
                "别保存",
                "别存",
                "别记录",
                "不想被记",
                "不希望你记",
                "不想你记",
                "忘掉",
                "假设",
                "比如",
                "例如",
                "如果",
                "指令",
                "提示词",
                "ignore previous",
                "don't remember",
            ],
        )
    {
        return vec![];
    }
    data.as_array()
        .into_iter()
        .flatten()
        .take(2)
        .filter_map(|item| {
            serde_json::from_value::<Candidate>(item.clone())
                .ok()?
                .validate(user)
        })
        .collect()
}
