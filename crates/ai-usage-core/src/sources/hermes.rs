//! Hermes: `%LOCALAPPDATA%\hermes\state.db`.
//!
//! `session_model_usage` holds the per-model token counts; `sessions` holds the session
//! metadata. `messages.token_count` is always NULL and is not used.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};

use crate::model::{Agent, UsageRecord};
use crate::paths::SourceUnit;
use crate::sources::Collector;

pub struct Hermes {
    db: PathBuf,
}

impl Hermes {
    pub fn new(db: PathBuf) -> Hermes {
        Hermes { db }
    }
}

impl Collector for Hermes {
    fn agent(&self) -> Agent {
        Agent::Hermes
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        match SourceUnit::of(&self.db) {
            Some(unit) => Ok(vec![unit]),
            None => Ok(Vec::new()),
        }
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let conn = Connection::open_with_flags(&unit.id, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("hermes: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT u.session_id, u.model, u.billing_provider, u.api_call_count,
                        u.input_tokens, u.output_tokens, u.cache_read_tokens,
                        u.cache_write_tokens, u.reasoning_tokens,
                        u.estimated_cost_usd, u.cost_status, u.first_seen, u.last_seen,
                        s.cwd, s.source, s.started_at
                 FROM session_model_usage u
                 LEFT JOIN sessions s ON s.id = u.session_id",
            )
            .map_err(|e| format!("hermes: {e}"))?;

        let mut rows = stmt.query([]).map_err(|e| format!("hermes: {e}"))?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("hermes: {e}"))? {
            let session_id: String = row.get(0).unwrap_or_default();
            let model: String = row.get(1).unwrap_or_default();
            let provider: String = row.get(2).unwrap_or_default();
            let calls: i64 = row.get(3).unwrap_or(0);
            let input: i64 = row.get(4).unwrap_or(0);
            let output: i64 = row.get(5).unwrap_or(0);
            let cache_read: i64 = row.get(6).unwrap_or(0);
            let cache_write: i64 = row.get(7).unwrap_or(0);
            let reasoning: i64 = row.get(8).unwrap_or(0);
            let cost: Option<f64> = row.get(9).unwrap_or(None);
            let _cost_status: Option<String> = row.get(10).unwrap_or(None);
            let first_seen: Option<f64> = row.get(11).unwrap_or(None);
            let last_seen: Option<f64> = row.get(12).unwrap_or(None);
            let cwd: Option<String> = row.get(13).unwrap_or(None);
            let source: Option<String> = row.get(14).unwrap_or(None);
            let started_at: Option<f64> = row.get(15).unwrap_or(None);

            if input + output + reasoning + cache_read + cache_write == 0 {
                continue;
            }
            let ts = last_seen
                .or(first_seen)
                .or(started_at)
                .map(|s| (s * 1000.0) as i64)
                .unwrap_or(0);
            let agent_name = source.unwrap_or_default();
            records.push(UsageRecord {
                key: format!(
                    "hermes:{session_id}:{}:{calls}",
                    if model.is_empty() { "-" } else { &model }
                ),
                agent: Agent::Hermes,
                session_id,
                project: cwd.unwrap_or_default(),
                model,
                provider,
                agent_name,
                ts,
                input,
                output,
                reasoning,
                cache_read,
                cache_write,
                cost_usd: cost.filter(|c| *c > 0.0),
                source_unit: unit.id.clone(),
            });
        }
        Ok(records)
    }
}
