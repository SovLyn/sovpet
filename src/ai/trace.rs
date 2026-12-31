// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use super::*;

pub(super) struct Trace {
    pub id: u64,
    pub started: Instant,
    pub status: u16,
}

impl Trace {
    pub fn start(source: &'static str) -> Self {
        let started = Instant::now();
        let id = crate::diagnostics::next_id();
        diag!(
            Info,
            "request.start",
            id = id,
            source = source,
            model = MODEL
        );
        Self {
            id,
            started,
            status: 0,
        }
    }

    pub fn response(&self, data: &Value) {
        // Never format arbitrary provider fields, including finish_reason.
        diag!(
            Debug,
            "request.response",
            id = self.id,
            finish = match data["choices"][0]["finish_reason"].as_str() {
                Some("stop") => "stop",
                Some("tool_calls") => "tool_calls",
                Some("length") => "length",
                Some("content_filter") => "content_filter",
                Some(_) => "other",
                None => "missing",
            }
        );
        if let Some(total) = data["usage"]["total_tokens"].as_u64() {
            diag!(Debug, "request.usage", id = self.id, total_tokens = total);
        }
    }

    pub fn finish<T>(&self, result: &Result<T, &'static str>) {
        // Only classify local error constants. Never log the string or infer
        // failure by comparing the model's successful answer to an error text.
        let outcome = match *result {
            Ok(_) => "ok",
            Err(CANCELLED) => "cancelled",
            Err(TIMEOUT_ERROR) => "timeout",
            Err(EMPTY_REPLY) => "empty",
            Err(INVALID_REPLY) => "invalid",
            Err(MISSING_KEY) => "credential_unavailable",
            Err(NETWORK_ERROR) => "network",
            Err(BUSY) => "busy",
            Err(CONFIG_CHANGED) => "config_changed",
            Err(STALE) => "stale",
            Err(_) if self.status != 0 && self.status != 200 => "http_error",
            Err(_) => "rejected",
        };
        let elapsed = self.started.elapsed().as_millis();
        if result.is_ok() || outcome == "cancelled" {
            diag!(
                Info,
                "request.end",
                id = self.id,
                status = self.status,
                result = outcome,
                elapsed_ms = elapsed
            );
        } else {
            diag!(
                Warn,
                "request.end",
                id = self.id,
                status = self.status,
                result = outcome,
                elapsed_ms = elapsed
            );
        }
    }
}
