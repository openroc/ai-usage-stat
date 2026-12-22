//! EasyClaw: `~/.easyclaw/agents/main/sessions/<uuid>.jsonl`.
//!
//! JSONL session logs. The `session` header carries the session id and cwd, a
//! `model_change` line sets the current model/provider, and assistant `message`
//! lines carry per-call usage (input/output/cacheRead/cacheWrite and cost).

use std::path::PathBuf;

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::sources::{collect_jsonl_files, parse_iso_millis};

pub struct EasyClaw {
    root: PathBuf,
}

impl EasyClaw {
    pub fn new(root: PathBuf) -> EasyClaw {
        EasyClaw { root }
    }
}

impl Collector for EasyClaw {
    fn agent(&self) -> Agent {
        Agent::EasyClaw
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        collect_jsonl_files(&self.root, &mut units);
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let text = std::fs::read_to_string(&unit.id).map_err(|e| format!("easyclaw: {e}"))?;
        let mut session_id = String::new();
        let mut cwd = String::new();
        let mut current_provider = String::new();
        let mut current_model = String::new();
        let mut records = Vec::new();

        for line in text.lines() {
            if line.len() < 2 {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            match value["type"].as_str().unwrap_or("") {
                "session" => {
                    session_id = value["id"].as_str().unwrap_or_default().to_string();
                    cwd = value["cwd"].as_str().unwrap_or_default().to_string();
                }
                "model_change" => {
                    current_provider = value["provider"].as_str().unwrap_or_default().to_string();
                    current_model = value["modelId"].as_str().unwrap_or_default().to_string();
                }
                "message" => {
                    let message = &value["message"];
                    if message["role"].as_str() != Some("assistant") {
                        continue;
                    }
                    let usage = &message["usage"];
                    let input = usage["input"].as_i64().unwrap_or(0).max(0);
                    let output = usage["output"].as_i64().unwrap_or(0).max(0);
                    let cache_read = usage["cacheRead"].as_i64().unwrap_or(0).max(0);
                    let cache_write = usage["cacheWrite"].as_i64().unwrap_or(0).max(0);
                    if input + output + cache_read + cache_write == 0 {
                        continue;
                    }
                    let message_id = value["id"].as_str().unwrap_or_default();
                    if session_id.is_empty() || message_id.is_empty() {
                        continue;
                    }
                    let provider = message["provider"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&current_provider)
                        .to_string();
                    let model = message["model"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&current_model)
                        .to_string();
                    let ts = value["timestamp"]
                        .as_str()
                        .and_then(parse_iso_millis)
                        .unwrap_or(0);
                    let cost = usage["cost"]["total"].as_f64().filter(|c| *c > 0.0);
                    records.push(UsageRecord {
                        key: format!("easyclaw:{session_id}:{message_id}"),
                        agent: Agent::EasyClaw,
                        session_id: session_id.clone(),
                        project: cwd.clone(),
                        model,
                        provider,
                        agent_name: String::new(),
                        ts,
                        input,
                        output,
                        reasoning: 0,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SourceUnit;

    fn unit(path: &std::path::Path) -> SourceUnit {
        SourceUnit::of(path).expect("unit")
    }

    #[test]
    fn reads_message_and_model_change() {
        let dir = std::env::temp_dir().join(format!("easyclaw-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let p = dir.join("s.jsonl");
        std::fs::write(
            &p,
            concat!(
                "{\"type\":\"session\",\"id\":\"sess1\",\"cwd\":\"C:/ws\"}\n",
                "{\"type\":\"model_change\",\"provider\":\"easyclaw\",\"modelId\":\"claude.sonnet-4.6\"}\n",
                "{\"type\":\"message\",\"id\":\"m1\",\"timestamp\":\"2026-03-22T15:24:58.513Z\",\"message\":{\"role\":\"assistant\",\"model\":\"claude.sonnet-4.6\",\"provider\":\"easyclaw\",\"usage\":{\"input\":3,\"output\":105,\"cacheRead\":0,\"cacheWrite\":20607,\"cost\":{\"total\":0}}}}\n",
                "{\"type\":\"message\",\"id\":\"m2\",\"timestamp\":\"2026-03-22T15:25:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n"
            ),
        )
        .expect("write");
        let c = EasyClaw::new(dir.clone());
        let units = c.units().expect("units");
        assert_eq!(units.len(), 1);
        let rows = c.read(&unit(&p)).expect("read");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, "easyclaw:sess1:m1");
        assert_eq!(rows[0].session_id, "sess1");
        assert_eq!(rows[0].project, "C:/ws");
        assert_eq!(rows[0].provider, "easyclaw");
        assert_eq!(rows[0].model, "claude.sonnet-4.6");
        assert_eq!(rows[0].input, 3);
        assert_eq!(rows[0].output, 105);
        assert_eq!(rows[0].cache_write, 20607);
        assert_eq!(rows[0].total_tokens(), 20715);
        assert_eq!(rows[0].cost_usd, None); // 0.0 filtered out
        assert!(rows[0].ts > 0);
    }
}
