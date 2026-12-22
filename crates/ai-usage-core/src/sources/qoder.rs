//! Qoder: `%APPDATA%\Qoder\SharedClientCache\cache\db\local.db`.
//!
//! One row per assistant message, holding the tokens of the request that produced
//! it. The prompt count includes the cached tokens, so the cache read is taken out
//! of the input here.
//!
//! Qoder picks the model itself and only writes the routing name (`auto`,
//! `efficient`), so no price book knows the model and the records stay unpriced.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;

pub struct Qoder {
    db: PathBuf,
}

impl Qoder {
    pub fn new(db: PathBuf) -> Qoder {
        Qoder { db }
    }
}

impl Collector for Qoder {
    fn agent(&self) -> Agent {
        Agent::Qoder
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        match SourceUnit::of(&self.db) {
            Some(unit) => Ok(vec![unit]),
            None => Ok(Vec::new()),
        }
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let conn = Connection::open_with_flags(&unit.id, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("qoder: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.session_id, m.model_info, m.token_info, m.gmt_create, s.project_uri
                 FROM chat_message m
                 LEFT JOIN chat_session s ON s.session_id = m.session_id
                 WHERE m.role = 'assistant' AND m.token_info IS NOT NULL AND m.token_info != ''
                 ORDER BY m.gmt_create",
            )
            .map_err(|e| format!("qoder: {e}"))?;

        let mut rows = stmt.query([]).map_err(|e| format!("qoder: {e}"))?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("qoder: {e}"))? {
            let id: String = row.get(0).unwrap_or_default();
            let session_id: String = row.get(1).unwrap_or_default();
            let model_info: String = row.get(2).unwrap_or_default();
            let token_info: String = row.get(3).unwrap_or_default();
            let ts: i64 = row.get(4).unwrap_or(0);
            let project: String = row.get(5).unwrap_or_default();

            if let Some(record) = build_record(&id, &session_id, &project, &model_info, &token_info, ts, &unit.id) {
                records.push(record);
            }
        }
        Ok(records)
    }
}

/// Turns one chat message into a record, or nothing when it used no tokens.
fn build_record(
    id: &str,
    session_id: &str,
    project: &str,
    model_info: &str,
    token_info: &str,
    ts: i64,
    source_unit: &str,
) -> Option<UsageRecord> {
    let tokens: Value = serde_json::from_str(token_info).unwrap_or(Value::Null);
    let prompt = tokens["prompt_tokens"].as_i64().unwrap_or(0);
    let completion = tokens["completion_tokens"].as_i64().unwrap_or(0);
    let cached = tokens["cached_tokens"].as_i64().unwrap_or(0);
    if prompt + completion == 0 {
        return None;
    }

    let model: Value = serde_json::from_str(model_info).unwrap_or(Value::Null);
    let model = model["model_key"].as_str().unwrap_or_default().to_string();
    Some(UsageRecord {
        key: format!("qoder:{id}"),
        agent: Agent::Qoder,
        session_id: session_id.to_string(),
        project: project.to_string(),
        model,
        provider: String::new(),
        agent_name: String::new(),
        ts,
        // The prompt count includes the cached tokens, so they are not counted twice.
        input: (prompt - cached).max(0),
        output: completion,
        reasoning: 0,
        cache_read: cached,
        cache_write: 0,
        cost_usd: None,
        host: "local".to_string(),
        source_unit: source_unit.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assistant_message_becomes_one_record() {
        let tokens = r#"{"prompt_tokens":22631,"completion_tokens":113,"cached_tokens":20764,"max_input_tokens":180000}"#;
        let record = build_record("m1", "s1", "h:\\code\\xt", r#"{"model_key":"auto"}"#, tokens, 1_779_526_145_630, "unit")
            .unwrap();

        assert_eq!(record.agent, Agent::Qoder);
        assert_eq!(record.session_id, "s1");
        assert_eq!(record.project, "h:\\code\\xt");
        assert_eq!(record.model, "auto");
        // The prompt count includes the cached tokens, so they are not counted twice.
        assert_eq!(record.input, 22631 - 20764);
        assert_eq!(record.cache_read, 20764);
        assert_eq!(record.output, 113);
    }

    #[test]
    fn a_message_without_tokens_is_left_out() {
        let tokens = r#"{"prompt_tokens":0,"completion_tokens":0,"cached_tokens":0}"#;
        assert!(build_record("m1", "s1", "", "", tokens, 0, "unit").is_none());
    }
}
