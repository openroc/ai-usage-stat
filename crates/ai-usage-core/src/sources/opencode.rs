//! OpenCode: `~/.local/share/opencode/opencode.db`.
//!
//! The legacy `session`/`message` tables are fully duplicated by `session_v2` and
//! `session_message`, so only the v2 pair is read.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;

pub struct OpenCode {
    db: PathBuf,
}

impl OpenCode {
    pub fn new(db: PathBuf) -> OpenCode {
        OpenCode { db }
    }
}

impl Collector for OpenCode {
    fn agent(&self) -> Agent {
        Agent::OpenCode
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        match SourceUnit::of(&self.db) {
            Some(unit) => Ok(vec![unit]),
            None => Ok(Vec::new()),
        }
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let conn = Connection::open_with_flags(&unit.id, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("opencode: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.session_id, m.time_created, m.data, s.directory
                 FROM session_message m JOIN session_v2 s ON s.id = m.session_id
                 WHERE m.type = 'assistant'
                 ORDER BY m.time_created",
            )
            .map_err(|e| format!("opencode: {e}"))?;

        let mut rows = stmt
            .query([])
            .map_err(|e| format!("opencode: {e}"))?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("opencode: {e}"))? {
            let id: String = row.get(0).unwrap_or_default();
            let session_id: String = row.get(1).unwrap_or_default();
            let time_created: i64 = row.get(2).unwrap_or(0);
            let data: String = row.get(3).unwrap_or_default();
            let directory: String = row.get(4).unwrap_or_default();

            let Ok(v) = serde_json::from_str::<Value>(&data) else { continue };
            let tokens = &v["tokens"];
            let cache = &tokens["cache"];
            let input = tokens["input"].as_i64().unwrap_or(0);
            let output = tokens["output"].as_i64().unwrap_or(0);
            let reasoning = tokens["reasoning"].as_i64().unwrap_or(0);
            let cache_read = cache["read"].as_i64().unwrap_or(0);
            let cache_write = cache["write"].as_i64().unwrap_or(0);
            if input + output + reasoning + cache_read + cache_write == 0 {
                continue;
            }

            let provider = v["model"]["providerID"].as_str().unwrap_or_default().to_string();
            let model = v["model"]["id"].as_str().unwrap_or_default().to_string();
            let agent_name = v["agent"].as_str().unwrap_or_default().to_string();
            let ts = v["time"]["created"].as_i64().unwrap_or(time_created);
            let cost = v["cost"].as_f64().filter(|c| *c > 0.0);

            records.push(UsageRecord {
                key: format!("opencode:{id}"),
                agent: Agent::OpenCode,
                session_id,
                project: directory,
                model,
                provider,
                agent_name,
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
        Ok(records)
    }
}
