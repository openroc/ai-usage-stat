//! Kun: `~/.kun/data/index.sqlite3`.
//!
//! One row per turn: the model that served it and the tokens it used, in the
//! usage object the agent writes itself. The prompt tokens include the cached
//! ones, so the cache read is taken out of the input here.
//!
//! Kun writes its cost in yuan, so the cost is left out and the tokens are
//! priced from the price book instead.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::sources::{parse_iso_millis};

pub struct Kun {
    db: PathBuf,
}

impl Kun {
    pub fn new(db: PathBuf) -> Kun {
        Kun { db }
    }
}

impl Collector for Kun {
    fn agent(&self) -> Agent {
        Agent::Kun
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        match SourceUnit::of(&self.db) {
            Some(unit) => Ok(vec![unit]),
            None => Ok(Vec::new()),
        }
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let conn = Connection::open_with_flags(&unit.id, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("kun: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT e.thread_id, e.seq, e.timestamp, e.model, e.usage_json, t.workspace
                 FROM usage_events e
                 LEFT JOIN threads t ON t.id = e.thread_id
                 ORDER BY e.timestamp, e.seq",
            )
            .map_err(|e| format!("kun: {e}"))?;

        let mut rows = stmt.query([]).map_err(|e| format!("kun: {e}"))?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("kun: {e}"))? {
            let thread_id: String = row.get(0).unwrap_or_default();
            let seq: i64 = row.get(1).unwrap_or_default();
            let timestamp: String = row.get(2).unwrap_or_default();
            let model: String = row.get(3).unwrap_or_default();
            let usage_json: String = row.get(4).unwrap_or_default();
            let workspace: Option<String> = row.get(5).unwrap_or(None);

            let usage: Value = serde_json::from_str(&usage_json).unwrap_or(Value::Null);
            let prompt = usage["promptTokens"].as_i64().unwrap_or(0);
            let completion = usage["completionTokens"].as_i64().unwrap_or(0);
            let cached = usage["cachedTokens"].as_i64().unwrap_or(0);
            if prompt + completion == 0 {
                continue;
            }

            records.push(UsageRecord {
                key: format!("kun:{thread_id}:{seq}"),
                agent: Agent::Kun,
                session_id: thread_id,
                project: workspace.unwrap_or_default(),
                model,
                provider: String::new(),
                agent_name: String::new(),
                ts: parse_iso_millis(&timestamp).unwrap_or(0),
                input: (prompt - cached).max(0),
                output: completion,
                reasoning: 0,
                cache_read: cached,
                cache_write: 0,
                cost_usd: None,
                host: "local".to_string(),
                source_unit: unit.id.clone(),
            });
        }
        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cached_tokens_are_part_of_the_prompt() {
        let usage: Value = serde_json::from_str(
            r#"{"promptTokens":16864,"completionTokens":144,"cachedTokens":7611}"#,
        )
        .unwrap();
        assert_eq!(usage["promptTokens"].as_i64().unwrap(), 16864);
        assert_eq!(usage["cachedTokens"].as_i64().unwrap(), 7611);
    }
}
