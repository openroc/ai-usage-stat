//! Roo Code: the VS Code extension, in
//! `%APPDATA%\Code\User\globalStorage\rooveterinaryinc.roo-cline\tasks\<task>\`.
//! The same folders exist under `%APPDATA%\Void\...`, so both roots are read.
//!
//! Every task folder keeps a `ui_messages.json` with one line per request; the
//! request line carries the usage of that request: the tokens in and out, the
//! cache it read and wrote, and the cost the extension computed. The totals of
//! those lines add up to the totals the extension writes in `history_item.json`.
//!
//! The extension does not record which model served the request, only which API
//! profile it used, so the model stays unknown and the records are not priced.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;

pub struct RooCode {
    roots: Vec<PathBuf>,
}

impl RooCode {
    pub fn new(roots: Vec<PathBuf>) -> RooCode {
        RooCode { roots }
    }
}

impl Collector for RooCode {
    fn agent(&self) -> Agent {
        Agent::RooCode
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        for root in &self.roots {
            let Ok(entries) = std::fs::read_dir(root) else { continue };
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let messages = path.join("ui_messages.json");
                if !messages.exists() {
                    continue;
                }
                if let Some(unit) = SourceUnit::of(&messages) {
                    units.push(unit);
                }
            }
        }
        units.sort_by(|a, b| a.id.cmp(&b.id));
        units.dedup_by(|a, b| a.id == b.id);
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let text = std::fs::read_to_string(&unit.id).map_err(|e| format!("roocode: {e}"))?;
        Ok(parse(&text, &unit.id))
    }
}

/// Parses one task file into records.
fn parse(text: &str, unit_id: &str) -> Vec<UsageRecord> {
    let task_id = Path::new(unit_id)
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // The task folder also holds the totals of the task and the folder it ran in.
    let history = read_history(unit_id);
    let workspace = history
        .as_ref()
        .and_then(|h| h["workspace"].as_str())
        .unwrap_or_default()
        .to_string();
    let profile = history
        .as_ref()
        .and_then(|h| h["apiConfigName"].as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string();

    let Ok(messages) = serde_json::from_str::<Vec<Value>>(text) else { return Vec::new() };
    let mut records = Vec::new();
    for message in messages {
        if message["say"].as_str() != Some("api_req_started") {
            continue;
        }
        // The usage sits in a JSON string inside the message.
        let Ok(usage) = serde_json::from_str::<Value>(message["text"].as_str().unwrap_or(""))
        else {
            continue;
        };
        let input = usage["tokensIn"].as_i64().unwrap_or(0);
        let output = usage["tokensOut"].as_i64().unwrap_or(0);
        let cache_read = usage["cacheReads"].as_i64().unwrap_or(0);
        let cache_write = usage["cacheWrites"].as_i64().unwrap_or(0);
        if input + output + cache_read + cache_write == 0 {
            continue;
        }
        let ts = message["ts"].as_i64().unwrap_or(0);
        let cost = usage["cost"].as_f64().filter(|c| *c > 0.0);

        records.push(UsageRecord {
            key: format!("roocode:{task_id}:{ts}"),
            agent: Agent::RooCode,
            session_id: task_id.clone(),
            project: workspace.clone(),
            model: profile.clone(),
            provider: String::new(),
            agent_name: String::new(),
            ts,
            input,
            output,
            reasoning: 0,
            cache_read,
            cache_write,
            cost_usd: cost,
            host: "local".to_string(),
            source_unit: unit_id.to_string(),
        });
    }
    records
}

/// The summary the extension writes next to the messages.
fn read_history(unit_id: &str) -> Option<Value> {
    let path = Path::new(unit_id).parent()?.join("history_item.json");
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_line_becomes_one_record() {
        let line = r#"[{"ts":1775900984771,"type":"say","say":"api_req_started",
            "text":"{\"apiProtocol\":\"anthropic\",\"tokensIn\":12168,\"tokensOut\":71,\"cacheWrites\":6889,\"cacheReads\":5207,\"cost\":0.002917395}"}]"#;
        let records = parse(&line.replace('\n', ""), "unit");

        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r.agent, Agent::RooCode);
        assert_eq!(r.input, 12168);
        assert_eq!(r.output, 71);
        assert_eq!(r.cache_read, 5207);
        assert_eq!(r.cache_write, 6889);
        assert_eq!(r.cost_usd, Some(0.002917395));
        assert_eq!(r.ts, 1775900984771);
    }

    #[test]
    fn a_message_without_usage_is_left_out() {
        let line = r#"[{"ts":1775900984727,"type":"say","say":"text","text":"hello"}]"#;
        assert!(parse(line, "unit").is_empty());
    }
}
