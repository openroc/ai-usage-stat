//! OMP: `~/.omp/agent/sessions/<encoded-cwd>/<timestamp>_<uuid>.jsonl`.
//!
//! Plain JSONL. The session header carries the id and the working directory, the
//! assistant messages carry the usage of the model call, and the side jobs of the
//! agent (the title of a session) are written as `model_usage` entries with the
//! same usage shape.

use std::path::PathBuf;

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::sources::{collect_jsonl_files, parse_iso_millis};

pub struct Omp {
    root: PathBuf,
}

impl Omp {
    pub fn new(root: PathBuf) -> Omp {
        Omp { root }
    }
}

impl Collector for Omp {
    fn agent(&self) -> Agent {
        Agent::Omp
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        collect_jsonl_files(&self.root, &mut units);
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let text = std::fs::read_to_string(&unit.id).map_err(|e| format!("omp: {e}"))?;
        let mut session_id = String::new();
        let mut cwd = String::new();
        let mut records = Vec::new();

        for line in text.lines() {
            if line.len() < 2 {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            match v["type"].as_str().unwrap_or("") {
                "session" => {
                    session_id = v["id"].as_str().unwrap_or_default().to_string();
                    cwd = v["cwd"].as_str().unwrap_or_default().to_string();
                }
                "message" => {
                    let message = &v["message"];
                    if message["role"].as_str() != Some("assistant") {
                        continue;
                    }
                    let usage = &message["usage"];
                    let record = build_record(
                        &session_id,
                        &cwd,
                        v["id"].as_str().unwrap_or_default(),
                        usage,
                        message["model"].as_str().unwrap_or_default(),
                        message["provider"].as_str().unwrap_or_default(),
                        message["timestamp"]
                            .as_i64()
                            .or_else(|| parse_iso_millis(v["timestamp"].as_str().unwrap_or("")))
                            .unwrap_or(0),
                        &unit.id,
                    );
                    records.extend(record);
                }
                "model_usage" => {
                    let record = build_record(
                        &session_id,
                        &cwd,
                        v["id"].as_str().unwrap_or_default(),
                        &v["usage"],
                        v["model"].as_str().unwrap_or_default(),
                        v["provider"].as_str().unwrap_or_default(),
                        parse_iso_millis(v["timestamp"].as_str().unwrap_or("")).unwrap_or(0),
                        &unit.id,
                    );
                    records.extend(record);
                }
                _ => {}
            }
        }
        Ok(records)
    }
}

/// Turns one usage object into a record, or nothing when the call used no tokens.
fn build_record(
    session_id: &str,
    cwd: &str,
    id: &str,
    usage: &Value,
    model: &str,
    provider: &str,
    ts: i64,
    source_unit: &str,
) -> Option<UsageRecord> {
    let input = usage["input"].as_i64().unwrap_or(0);
    let output = usage["output"].as_i64().unwrap_or(0);
    let cache_read = usage["cacheRead"].as_i64().unwrap_or(0);
    let cache_write = usage["cacheWrite"].as_i64().unwrap_or(0);
    if input + output + cache_read + cache_write == 0 {
        return None;
    }
    let cost = usage["cost"]["total"].as_f64().filter(|c| *c > 0.0);
    Some(UsageRecord {
        key: format!("omp:{session_id}:{id}"),
        agent: Agent::Omp,
        session_id: session_id.to_string(),
        project: cwd.to_string(),
        model: model.to_string(),
        provider: provider.to_string(),
        agent_name: String::new(),
        ts,
        input,
        output,
        reasoning: 0,
        cache_read,
        cache_write,
        cost_usd: cost,
        host: "local".to_string(),
        source_unit: source_unit.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assistant_message_becomes_one_record() {
        let usage = serde_json::json!({
            "input": 7755, "output": 11, "cacheRead": 188, "cacheWrite": 0,
            "totalTokens": 7954,
            "cost": {"input": 0.0024, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0, "total": 0.0024}
        });
        let record = build_record("s1", "S:\\tmp", "m1", &usage, "MiniMax-M2.7", "minimax-code-cn", 1, "unit")
            .unwrap();

        assert_eq!(record.agent, Agent::Omp);
        assert_eq!(record.key, "omp:s1:m1");
        assert_eq!(record.model, "MiniMax-M2.7");
        assert_eq!(record.provider, "minimax-code-cn");
        assert_eq!(record.input, 7755);
        assert_eq!(record.output, 11);
        assert_eq!(record.cache_read, 188);
        assert_eq!(record.total_tokens(), 7954);
        assert_eq!(record.cost_usd, Some(0.0024));
    }

    #[test]
    fn a_call_without_tokens_is_left_out() {
        let usage = serde_json::json!({"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0});
        assert!(build_record("s1", "S:\\tmp", "m1", &usage, "m", "p", 0, "unit").is_none());
    }
}
