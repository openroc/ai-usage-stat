//! Pi: `~/.pi/agent/sessions/<encoded-cwd>/<timestamp>_<uuid>.jsonl`.
//!
//! Plain JSONL. The first line is the session header, later lines are model changes and
//! messages; usage sits on the assistant messages.

use std::path::PathBuf;

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::sources::{collect_jsonl_files, parse_iso_millis};

pub struct Pi {
    root: PathBuf,
}

impl Pi {
    pub fn new(root: PathBuf) -> Pi {
        Pi { root }
    }
}

impl Collector for Pi {
    fn agent(&self) -> Agent {
        Agent::Pi
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        collect_jsonl_files(&self.root, &mut units);
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let text = std::fs::read_to_string(&unit.id).map_err(|e| format!("pi: {e}"))?;
        let mut session_id = String::new();
        let mut cwd = String::new();
        let mut provider = String::new();
        let mut model = String::new();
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
                "model_change" => {
                    provider = v["provider"].as_str().unwrap_or_default().to_string();
                    model = v["modelId"].as_str().unwrap_or_default().to_string();
                }
                "message" => {
                    let message = &v["message"];
                    if message["role"].as_str() != Some("assistant") {
                        continue;
                    }
                    let usage = &message["usage"];
                    let input = usage["input"].as_i64().unwrap_or(0);
                    let output = usage["output"].as_i64().unwrap_or(0);
                    let reasoning = usage["reasoning"].as_i64().unwrap_or(0);
                    let cache_read = usage["cacheRead"].as_i64().unwrap_or(0);
                    let cache_write = usage["cacheWrite"].as_i64().unwrap_or(0);
                    if input + output + reasoning + cache_read + cache_write == 0 {
                        continue;
                    }
                    let record_provider = message["provider"].as_str().unwrap_or(&provider).to_string();
                    let record_model = message["model"].as_str().unwrap_or(&model).to_string();
                    let cost = usage["cost"]["total"].as_f64().filter(|c| *c > 0.0);
                    let ts = message["timestamp"]
                        .as_i64()
                        .or_else(|| parse_iso_millis(v["timestamp"].as_str().unwrap_or("")))
                        .unwrap_or(0);
                    let id = v["id"].as_str().unwrap_or_default();
                    records.push(UsageRecord {
                        key: format!("pi:{session_id}:{id}"),
                        agent: Agent::Pi,
                        session_id: session_id.clone(),
                        project: cwd.clone(),
                        model: record_model,
                        provider: record_provider,
                        agent_name: String::new(),
                        ts,
                        input,
                        output,
                        reasoning,
                        cache_read,
                        cache_write,
                        cost_usd: cost,
                        host: "local".to_string(),
                        source_unit: unit.id.clone(),
                    });
                }
                _ => {}
            }
        }
        Ok(records)
    }
}
