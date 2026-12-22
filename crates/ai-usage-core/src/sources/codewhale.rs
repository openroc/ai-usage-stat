//! CodeWhale: `~/.codewhale/sessions/<session-id>.json`.
//!
//! One JSON file per session. The usage sits in the metadata: `total_tokens` for
//! the whole session, the model that served it and the workspace it ran in. There
//! is no per-turn usage and no split of the total, so the total is counted as
//! input — the token count is exact, the split and with it the price is not.
//!
//! The cost of a session is zero, because CodeWhale runs on a plan.

use std::path::PathBuf;

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::sources::{parse_iso_millis};

pub struct CodeWhale {
    root: PathBuf,
}

impl CodeWhale {
    pub fn new(root: PathBuf) -> CodeWhale {
        CodeWhale { root }
    }
}

impl Collector for CodeWhale {
    fn agent(&self) -> Agent {
        Agent::CodeWhale
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        // The session files sit directly in the folder; the sub folders hold the
        // artefacts of a session, which carry no usage.
        let Ok(entries) = std::fs::read_dir(&self.root) else { return Ok(units) };
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_dir() || path.extension().map(|e| e != "json").unwrap_or(true) {
                continue;
            }
            if let Some(unit) = SourceUnit::of(&path) {
                units.push(unit);
            }
        }
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let text = std::fs::read_to_string(&unit.id).map_err(|e| format!("codewhale: {e}"))?;
        Ok(parse(&text, &unit.id))
    }
}

/// Parses one session file into records.
fn parse(text: &str, unit_id: &str) -> Vec<UsageRecord> {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let metadata = &v["metadata"];
    let total = metadata["total_tokens"].as_i64().unwrap_or(0);
    if total == 0 {
        return Vec::new();
    }

    let session_id = metadata["id"].as_str().unwrap_or_default().to_string();
    let project = metadata["workspace"].as_str().unwrap_or_default().to_string();
    let model = metadata["model"].as_str().unwrap_or_default().to_string();
    let ts = parse_iso_millis(metadata["created_at"].as_str().unwrap_or("")).unwrap_or(0);

    vec![UsageRecord {
        key: format!("codewhale:{session_id}"),
        agent: Agent::CodeWhale,
        session_id,
        project,
        model,
        provider: String::new(),
        agent_name: String::new(),
        ts,
        // The session total is the only number there is, and it is counted as input.
        input: total,
        output: 0,
        reasoning: 0,
        cache_read: 0,
        cache_write: 0,
        cost_usd: None,
        host: "local".to_string(),
        source_unit: unit_id.to_string(),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_becomes_one_record() {
        let text = r#"{"schema_version":1,"metadata":{"id":"s1","total_tokens":1234,
            "model":"MiniMax-M2.7","workspace":"H:\\code\\work",
            "created_at":"2026-06-18T05:06:46.812506600Z"},"messages":[]}"#;
        let records = parse(text.replace('\n', "").as_str(), "unit");

        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r.agent, Agent::CodeWhale);
        assert_eq!(r.session_id, "s1");
        assert_eq!(r.project, "H:\\code\\work");
        assert_eq!(r.model, "MiniMax-M2.7");
        assert_eq!(r.total_tokens(), 1234);
    }

    #[test]
    fn a_session_without_usage_is_left_out() {
        let text = r#"{"schema_version":1,"metadata":{"id":"s1","total_tokens":0}}"#;
        assert!(parse(text, "unit").is_empty());
    }
}
