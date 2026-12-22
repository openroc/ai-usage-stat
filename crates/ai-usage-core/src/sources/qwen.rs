//! Qwen Code: `~/.qwen/projects/<encoded-cwd>/chats/<session-id>.jsonl`.
//!
//! Plain JSONL. The assistant lines carry `usageMetadata` in the Gemini shape:
//! `promptTokenCount` already includes the cached tokens, so the cache read is
//! taken out of the input here to keep the two apart. `thoughtsTokenCount` sits
//! next to `candidatesTokenCount` rather than inside it.
//!
//! Qwen Code does not record which provider served the request, so the provider
//! stays empty and the price book can only match these records by model name.

use std::path::PathBuf;

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::sources::{collect_jsonl_files, parse_iso_millis};

pub struct QwenCode {
    root: PathBuf,
}

impl QwenCode {
    pub fn new(root: PathBuf) -> QwenCode {
        QwenCode { root }
    }
}

impl Collector for QwenCode {
    fn agent(&self) -> Agent {
        Agent::QwenCode
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        collect_jsonl_files(&self.root, &mut units);
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let text = std::fs::read_to_string(&unit.id).map_err(|e| format!("qwen: {e}"))?;
        Ok(parse(&text, &unit.id))
    }
}

/// Parses one chat file into records.
fn parse(text: &str, unit_id: &str) -> Vec<UsageRecord> {
    // The file name is the session id when a line does not carry one.
    let file_session = unit_id
        .rsplit(['/', '\\'])
        .next()
        .and_then(|name| name.strip_suffix(".jsonl"))
        .unwrap_or_default()
        .to_string();
    let mut records = Vec::new();

    for line in text.lines() {
        if line.len() < 2 {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["type"].as_str() != Some("assistant") {
            continue;
        }
        let usage = &v["usageMetadata"];
        let prompt = usage["promptTokenCount"].as_i64().unwrap_or(0);
        let cached = usage["cachedContentTokenCount"].as_i64().unwrap_or(0);
        let output = usage["candidatesTokenCount"].as_i64().unwrap_or(0);
        let reasoning = usage["thoughtsTokenCount"].as_i64().unwrap_or(0);
        if prompt + output + reasoning == 0 {
            continue;
        }
        // The prompt count includes the cached tokens, so they are taken out of it.
        let input = (prompt - cached).max(0);

        let session_id = v["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&file_session)
            .to_string();
        let project = v["cwd"].as_str().unwrap_or_default().to_string();
        let model = v["model"].as_str().unwrap_or_default().to_string();
        let ts = parse_iso_millis(v["timestamp"].as_str().unwrap_or("")).unwrap_or(0);
        let uuid = v["uuid"].as_str().unwrap_or_default();

        records.push(UsageRecord {
            key: format!("qwen:{session_id}:{uuid}"),
            agent: Agent::QwenCode,
            session_id,
            project,
            model,
            provider: String::new(),
            agent_name: String::new(),
            ts,
            input,
            output,
            reasoning,
            cache_read: cached,
            cache_write: 0,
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
    fn an_assistant_line_becomes_one_record() {
        let line = r#"{"type":"assistant","uuid":"u1","sessionId":"s1","cwd":"S:\\tmp\\work",
            "timestamp":"2026-12-16T10:48:20.726Z","model":"qwen3-coder-plus",
            "usageMetadata":{"promptTokenCount":12035,"candidatesTokenCount":12,
            "thoughtsTokenCount":5,"totalTokenCount":12052,
            "cachedContentTokenCount":128}}"#;
        let records = parse(line.replace('\n', "").as_str(), "unit");

        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r.agent, Agent::QwenCode);
        assert_eq!(r.session_id, "s1");
        assert_eq!(r.project, "S:\\tmp\\work");
        assert_eq!(r.model, "qwen3-coder-plus");
        // The prompt count includes the cached tokens, so they are not counted twice.
        assert_eq!(r.input, 12035 - 128);
        assert_eq!(r.cache_read, 128);
        assert_eq!(r.output, 12);
        assert_eq!(r.reasoning, 5);
        assert_eq!(r.total_tokens(), 12052);
    }

    #[test]
    fn other_lines_are_ignored() {
        let line = r#"{"type":"system","systemPayload":{"uiEvent":{"model":"qwen"}}}"#;
        assert!(parse(line, "unit").is_empty());
    }
}
