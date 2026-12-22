//! deveco: `~/.local/share/deveco/deveco.db`.
//!
//! One row per message, with the message itself written as JSON. The assistant
//! messages carry the tokens of the model call and the model that served it.
//!
//! The cost is written as zero, so the tokens are priced from the price book
//! instead.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;

pub struct Deveco {
    db: PathBuf,
}

impl Deveco {
    pub fn new(db: PathBuf) -> Deveco {
        Deveco { db }
    }
}

impl Collector for Deveco {
    fn agent(&self) -> Agent {
        Agent::Deveco
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        match SourceUnit::of(&self.db) {
            Some(unit) => Ok(vec![unit]),
            None => Ok(Vec::new()),
        }
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let conn = Connection::open_with_flags(&unit.id, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("deveco: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.session_id, m.time_created, m.data, s.directory, s.model
                 FROM message m
                 LEFT JOIN session s ON s.id = m.session_id
                 ORDER BY m.time_created",
            )
            .map_err(|e| format!("deveco: {e}"))?;

        let mut rows = stmt.query([]).map_err(|e| format!("deveco: {e}"))?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("deveco: {e}"))? {
            let id: String = row.get(0).unwrap_or_default();
            let session_id: String = row.get(1).unwrap_or_default();
            let created: i64 = row.get(2).unwrap_or(0);
            let data: String = row.get(3).unwrap_or_default();
            let directory: String = row.get(4).unwrap_or_default();
            let session_model: String = row.get(5).unwrap_or_default();

            if let Some(record) =
                build_record(&id, &session_id, &directory, &session_model, &data, created, &unit.id)
            {
                records.push(record);
            }
        }
        Ok(records)
    }
}

/// Turns one message into a record, or nothing when it is not an assistant message
/// that used tokens.
fn build_record(
    id: &str,
    session_id: &str,
    directory: &str,
    session_model: &str,
    data: &str,
    created: i64,
    source_unit: &str,
) -> Option<UsageRecord> {
    let message: Value = serde_json::from_str(data).unwrap_or(Value::Null);
    if message["role"].as_str() != Some("assistant") {
        return None;
    }
    let tokens = &message["tokens"];
    let input = tokens["input"].as_i64().unwrap_or(0);
    let output = tokens["output"].as_i64().unwrap_or(0);
    let reasoning = tokens["reasoning"].as_i64().unwrap_or(0);
    let cache_read = tokens["cache"]["read"].as_i64().unwrap_or(0);
    let cache_write = tokens["cache"]["write"].as_i64().unwrap_or(0);
    if input + output + reasoning + cache_read + cache_write == 0 {
        return None;
    }

    // The model of the message, falling back to the model of the session.
    let session_model: Value = serde_json::from_str(session_model).unwrap_or(Value::Null);
    let model = message["modelID"]
        .as_str()
        .or_else(|| message["model"]["modelID"].as_str())
        .or_else(|| session_model["id"].as_str())
        .unwrap_or_default()
        .to_string();
    let provider = message["providerID"]
        .as_str()
        .or_else(|| message["model"]["providerID"].as_str())
        .or_else(|| session_model["providerID"].as_str())
        .unwrap_or_default()
        .to_string();
    let cost = message["cost"].as_f64().filter(|c| *c > 0.0);
    let ts = message["time"]["created"].as_i64().unwrap_or(created);
    Some(UsageRecord {
        key: format!("deveco:{id}"),
        agent: Agent::Deveco,
        session_id: session_id.to_string(),
        project: directory.to_string(),
        model,
        provider,
        agent_name: message["agent"].as_str().unwrap_or_default().to_string(),
        ts,
        input,
        output,
        reasoning,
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
        let data = r#"{"role":"assistant","mode":"build","agent":"build","cost":0,
            "tokens":{"total":15801,"input":15662,"output":11,"reasoning":0,
            "cache":{"write":0,"read":128}},"modelID":"MiniMax-M2.7",
            "providerID":"custom-openai","time":{"created":1797175894790}}"#;
        let session_model = r#"{"id":"MiniMax-M2.7","providerID":"custom-openai"}"#;
        let record = build_record("m1", "s1", "S:/tmp", session_model, data, 0, "unit").unwrap();

        assert_eq!(record.agent, Agent::Deveco);
        assert_eq!(record.session_id, "s1");
        assert_eq!(record.project, "S:/tmp");
        assert_eq!(record.model, "MiniMax-M2.7");
        assert_eq!(record.provider, "custom-openai");
        assert_eq!(record.agent_name, "build");
        assert_eq!(record.input, 15662);
        assert_eq!(record.output, 11);
        assert_eq!(record.cache_read, 128);
        assert_eq!(record.total_tokens(), 15801);
    }

    #[test]
    fn a_user_message_is_left_out() {
        let data = r#"{"role":"user","time":{"created":1797175894645}}"#;
        assert!(build_record("m1", "s1", "S:/tmp", "", data, 0, "unit").is_none());
    }
}
