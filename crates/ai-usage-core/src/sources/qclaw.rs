//! QClaw: `~/.qclaw/agents/<agent>/sessions/<session-id>.jsonl`.
//!
//! Plain JSONL, one line per message. The assistant lines carry the usage of the
//! model call: `input`, `output`, `cacheRead` and `cacheWrite`, and `totalTokens`
//! is their sum. The calls that never reached the model — an idle timeout, an
//! abort — report zeros and are left out.
//!
//! Next to the sessions are the `*.trajectory.jsonl` files, which repeat the same
//! messages in another format without any usage, so they are not read.
//!
//! QClaw picks the model itself, so the model is always `modelroute` and the
//! provider is the agent itself. No price book knows that model, so the records
//! stay unpriced.

use std::path::PathBuf;

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::sources::{collect_jsonl_files, parse_iso_millis};

pub struct QClaw {
    root: PathBuf,
}

impl QClaw {
    pub fn new(root: PathBuf) -> QClaw {
        QClaw { root }
    }
}

impl Collector for QClaw {
    fn agent(&self) -> Agent {
        Agent::QClaw
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        collect_jsonl_files(&self.root, &mut units);
        units.retain(|u| !u.id.ends_with(".trajectory.jsonl"));
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let text = std::fs::read_to_string(&unit.id).map_err(|e| format!("qclaw: {e}"))?;
        Ok(parse(&text, &unit.id))
    }
}

/// Parses one session file into records.
fn parse(text: &str, unit_id: &str) -> Vec<UsageRecord> {
    // The file name is the session id.
    let file_session = unit_id
        .rsplit(['/', '\\'])
        .next()
        .and_then(|name| name.strip_suffix(".jsonl"))
        .unwrap_or_default()
        .to_string();
    // The agent folder is the closest thing to a project that the file knows.
    let file_agent = unit_id
        .rsplit(['/', '\\'])
        .nth(2)
        .unwrap_or_default()
        .to_string();
    let mut records = Vec::new();

    for line in text.lines() {
        if line.len() < 2 {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["type"].as_str() != Some("message") {
            continue;
        }
        let message = &v["message"];
        if message["role"].as_str() != Some("assistant") {
            continue;
        }
        let usage = &message["usage"];

        let input = usage["input"].as_i64().unwrap_or(0);
        let output = usage["output"].as_i64().unwrap_or(0);
        let cache_read = usage["cacheRead"].as_i64().unwrap_or(0);
        let cache_write = usage["cacheWrite"].as_i64().unwrap_or(0);
        if input + output + cache_read + cache_write == 0 {
            continue;
        }

        let model = message["model"].as_str().unwrap_or_default().to_string();
        let provider = message["provider"].as_str().unwrap_or_default().to_string();
        // The timestamp of the line is the ISO one, the message carries epoch millis.
        let ts = parse_iso_millis(v["timestamp"].as_str().unwrap_or(""))
            .unwrap_or_else(|| message["timestamp"].as_i64().unwrap_or(0));
        let message_id = v["id"].as_str().unwrap_or_default();

        records.push(UsageRecord {
            key: format!("qclaw:{file_session}:{message_id}"),
            agent: Agent::QClaw,
            session_id: file_session.clone(),
            project: file_agent.clone(),
            model,
            provider,
            agent_name: String::new(),
            ts,
            input,
            output,
            reasoning: 0,
            cache_read,
            cache_write,
            cost_usd: None,
            host: "local".to_string(),
            source_unit: unit_id.to_string(),
        });
    }
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assistant_message_becomes_one_record() {
        let line = r#"{"type":"message","id":"m1","parentId":"p0",
            "timestamp":"2026-04-17T08:02:05.642Z",
            "message":{"role":"assistant","provider":"qclaw","model":"modelroute",
            "usage":{"input":24972,"output":682,"cacheRead":139,"cacheWrite":0,
            "totalTokens":25793}}}"#;
        let records = parse(line.replace('\n', "").as_str(), "unit");

        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r.agent, Agent::QClaw);
        assert_eq!(r.model, "modelroute");
        assert_eq!(r.input, 24972);
        assert_eq!(r.output, 682);
        assert_eq!(r.cache_read, 139);
        assert_eq!(r.total_tokens(), 25793);
    }

    #[test]
    fn a_call_that_never_reached_the_model_is_left_out() {
        let line = r#"{"type":"message","id":"m1","timestamp":"2026-04-17T08:02:05.642Z",
            "message":{"role":"assistant","provider":"qclaw","model":"modelroute",
            "stopReason":"aborted","usage":{"input":0,"output":0,"cacheRead":0,
            "cacheWrite":0,"totalTokens":0}}}"#;
        assert!(parse(line.replace('\n', "").as_str(), "unit").is_empty());
    }

    #[test]
    fn other_messages_are_ignored() {
        let line = r#"{"type":"message","id":"m1","message":{"role":"user"}}"#;
        assert!(parse(line, "unit").is_empty());
    }
}
