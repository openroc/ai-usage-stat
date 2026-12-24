//! Freehand: `~/.freehand/sessions/<session-id>/log/journal.jsonl`.
//!
//! The journal of a session holds one `model_call` line per request to the
//! model, with the tokens it used and the cost it cost. The input includes the
//! cached tokens, so the cache read is taken out of the input here, and the
//! thinking tokens sit inside the output, so they are taken out of it as well.
//!
//! The provider and the model of a session are written in the `config.json`
//! next to it. The model of every call is in the journal itself, so a session
//! that changed its model keeps the right one on every call.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::sources::collect_jsonl_files;

pub struct Freehand {
    root: PathBuf,
}

impl Freehand {
    pub fn new(root: PathBuf) -> Freehand {
        Freehand { root }
    }
}

impl Collector for Freehand {
    fn agent(&self) -> Agent {
        Agent::Freehand
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        collect_jsonl_files(&self.root, &mut units);
        // Only the journal of a session holds its usage. The trace tree beside
        // the sessions keeps other jsonl files.
        units.retain(|unit| {
            Path::new(&unit.id)
                .file_name()
                .is_some_and(|name| name == "journal.jsonl")
        });
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let text = std::fs::read_to_string(&unit.id).map_err(|e| format!("freehand: {e}"))?;
        // The journal lies in the `log` folder of the session.
        let session_dir = Path::new(&unit.id)
            .parent()
            .and_then(|log| log.parent())
            .unwrap_or(Path::new(&unit.id));
        let session = read_json(&session_dir.join("session.json"));
        let config = read_json(&session_dir.join("config.json"));

        let session_id = match session["id"].as_str() {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => session_dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        let project = session["cwd"]
            .as_str()
            .filter(|cwd| !cwd.is_empty())
            .or_else(|| session["project"].as_str())
            .unwrap_or_default()
            .to_string();
        let provider = config["provider"].as_str().unwrap_or_default().to_string();
        let config_model = config["model"].as_str().unwrap_or_default();

        let mut records = Vec::new();
        for line in text.lines() {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if value["kind"].as_str() != Some("model_call") {
                continue;
            }
            let input_total = value["input_tokens"].as_i64().unwrap_or(0).max(0);
            let cached = value["cached_tokens"].as_i64().unwrap_or(0).max(0);
            let cache_write = value["cache_write_tokens"].as_i64().unwrap_or(0).max(0);
            let output_total = value["output_tokens"].as_i64().unwrap_or(0).max(0);
            let reasoning = value["reasoning_tokens"].as_i64().unwrap_or(0).max(0);
            if input_total + output_total + cache_write == 0 {
                continue;
            }
            let model = value["model"]
                .as_str()
                .filter(|model| !model.is_empty())
                .or_else(|| value["request_model"].as_str().filter(|model| !model.is_empty()))
                .unwrap_or(config_model)
                .to_string();
            // The turn counts the turns of the session, the request counts the
            // requests of the agent. Together they name one call.
            let turn = value["turn"].as_i64().unwrap_or(0);
            let request = value["request"].as_i64().unwrap_or(turn);
            records.push(UsageRecord {
                key: format!("freehand:{session_id}:{turn}:{request}"),
                agent: Agent::Freehand,
                session_id: session_id.clone(),
                project: project.clone(),
                model,
                provider: provider.clone(),
                agent_name: String::new(),
                ts: value["ts"].as_f64().map(|s| (s * 1000.0).round() as i64).unwrap_or(0),
                input: (input_total - cached).max(0),
                output: (output_total - reasoning).max(0),
                reasoning,
                cache_read: cached,
                cache_write,
                cost_usd: value["cost_usd"].as_f64().filter(|cost| *cost > 0.0),
                host: "local".to_string(),
                source_unit: unit.id.clone(),
            });
        }
        Ok(records)
    }
}

/// The contents of a json file, or nothing when it cannot be read.
fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One session folder with a journal, a session file and a config file.
    fn session(dir: &Path, name: &str, journal: &str, config: &str) -> PathBuf {
        let folder = dir.join(name).join("log");
        std::fs::create_dir_all(&folder).expect("mkdir");
        let path = folder.join("journal.jsonl");
        std::fs::write(&path, journal).expect("write");
        std::fs::write(dir.join(name).join("config.json"), config).expect("write");
        path
    }

    #[test]
    fn a_model_call_becomes_a_record() {
        let dir = std::env::temp_dir().join(format!("freehand-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        session(
            &dir,
            "20261219-165959-113780",
            concat!(
                "{\"ts\": 1797670802.496, \"turn\": 0, \"kind\": \"user\", \"text\": \"hi\"}\n",
                "{\"ts\": 1797670832.147, \"turn\": 1, \"kind\": \"model_call\", \"request\": 1, \"model\": \"MiniMax-M2.7\", \"status\": \"completed\", \"input_tokens\": 1352, \"cached_tokens\": 191, \"cache_write_tokens\": 0, \"output_tokens\": 30, \"reasoning_tokens\": 10, \"cost_usd\": null, \"latency_s\": 29.6}\n"
            ),
            r#"{"provider": "openai-chat", "model": "MiniMax-M2.7"}"#,
        );
        std::fs::write(
            dir.join("20261219-165959-113780/session.json"),
            r#"{"id": "20261219-165959-113780", "cwd": "/Users/roc/Agents"}"#,
        )
        .expect("write");

        let collector = Freehand::new(dir.clone());
        let units = collector.units().expect("units");
        assert_eq!(units.len(), 1);
        let rows = collector.read(&units[0]).expect("read");
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, "freehand:20261219-165959-113780:1:1");
        assert_eq!(rows[0].session_id, "20261219-165959-113780");
        assert_eq!(rows[0].project, "/Users/roc/Agents");
        assert_eq!(rows[0].provider, "openai-chat");
        assert_eq!(rows[0].model, "MiniMax-M2.7");
        // The cached tokens are part of the input, and the thinking tokens are
        // part of the output.
        assert_eq!(rows[0].input, 1161);
        assert_eq!(rows[0].cache_read, 191);
        assert_eq!(rows[0].output, 20);
        assert_eq!(rows[0].reasoning, 10);
        assert_eq!(rows[0].cache_write, 0);
        assert_eq!(rows[0].total_tokens(), 1382);
        assert_eq!(rows[0].cost_usd, None);
        assert_eq!(rows[0].ts, 1797670832147);
    }

    /// The other jsonl files of the agent are not its usage.
    #[test]
    fn only_the_journal_is_read() {
        let dir = std::env::temp_dir().join(format!("freehand-trace-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let trace = dir.join("trace/20261219-165959-113780");
        std::fs::create_dir_all(&trace).expect("mkdir");
        std::fs::write(trace.join("requests.jsonl"), "{}\n").expect("write");

        let collector = Freehand::new(dir.clone());
        let units = collector.units().expect("units");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(units.is_empty());
    }
}
