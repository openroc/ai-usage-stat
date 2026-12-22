//! DeepSeek Harness: `~/.dsh/sessions/<cwd-slug>/<session-id>/session.v*.jsonl.zstd`.
//!
//! One zstd frame per JSONL line, so the file is decoded frame by frame. Usage lives on
//! the `assistant/message` records; `totalTokens` is `input + output + cacheRead`, so the
//! three are kept apart and never added to `totalTokens` twice.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::zstd;

pub struct Dsh {
    root: PathBuf,
}

impl Dsh {
    pub fn new(root: PathBuf) -> Dsh {
        Dsh { root }
    }
}

impl Collector for Dsh {
    fn agent(&self) -> Agent {
        Agent::Dsh
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        collect_files(&self.root, &mut units);
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let mut session_id = String::new();
        let mut cwd = String::new();
        let mut preset = String::new();
        let mut records: Vec<UsageRecord> = Vec::new();

        zstd::for_each_line(Path::new(&unit.id), |line| {
            if line.len() < 2 {
                return;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            match v["type"].as_str().unwrap_or("") {
                "session" => {
                    session_id = v["id"].as_str().unwrap_or_default().to_string();
                    cwd = v["cwd"].as_str().unwrap_or_default().to_string();
                    preset = v["agentPreset"].as_str().unwrap_or_default().to_string();
                }
                "assistant/message" => {
                    let usage = &v["data"]["usage"];
                    let input = usage["inputTokens"].as_i64().unwrap_or(0);
                    let output = usage["outputTokens"].as_i64().unwrap_or(0);
                    let cache_read = usage["cacheReadTokens"].as_i64().unwrap_or(0);
                    if input + output + cache_read == 0 {
                        return;
                    }
                    let source = &v["data"]["message"]["source"];
                    let mut provider = source["provider"].as_str().unwrap_or_default().to_string();
                    let mut model = source["model"].as_str().unwrap_or_default().to_string();
                    if model.is_empty() {
                        let response = &source["replayState"]["response"];
                        provider = response["provider"].as_str().unwrap_or(&provider).to_string();
                        model = response["model"].as_str().unwrap_or_default().to_string();
                    }
                    let ts = v["time"].as_i64().unwrap_or(0);
                    let seq = v["seq"].as_i64().unwrap_or(0);
                    records.push(UsageRecord {
                        key: format!("dsh:{session_id}:{seq}"),
                        agent: Agent::Dsh,
                        session_id: session_id.clone(),
                        project: cwd.clone(),
                        model,
                        provider,
                        agent_name: preset.clone(),
                        ts,
                        input,
                        output,
                        reasoning: 0,
                        cache_read,
                        cache_write: 0,
                        cost_usd: None,
                        host: "local".to_string(),
                        source_unit: unit.id.clone(),
                    });
                }
                _ => {}
            }
        })?;

        Ok(records)
    }
}

fn collect_files(dir: &Path, out: &mut Vec<SourceUnit>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.extension().map(|e| e == "zstd").unwrap_or(false) {
            if let Some(unit) = SourceUnit::of(&path) {
                out.push(unit);
            }
        }
    }
}
