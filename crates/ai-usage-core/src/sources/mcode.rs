//! minimax Code: `~/.minimax/v2/sqlite/runtime-state.sqlite`.
//!
//! The older `~/.minimax/sqlite.db` holds an older, smaller window of the same data and
//! is skipped so nothing is counted twice.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};

use crate::model::{Agent, UsageRecord};
use crate::paths::SourceUnit;
use crate::sources::{Collector, split_model};

pub struct Mcode {
    db: PathBuf,
}

impl Mcode {
    pub fn new(db: PathBuf) -> Mcode {
        Mcode { db }
    }
}

impl Collector for Mcode {
    fn agent(&self) -> Agent {
        Agent::Mcode
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        match SourceUnit::of(&self.db) {
            Some(unit) => Ok(vec![unit]),
            None => Ok(Vec::new()),
        }
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let conn = Connection::open_with_flags(&unit.id, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("mcode: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT u.id, u.session_id, u.agent_name, u.framework_type, u.model, u.ts,
                        u.input_tokens, u.output_tokens, u.reasoning_tokens,
                        u.cache_read_tokens, u.cache_write_tokens, u.cost_usd,
                        s.workspace_dir
                 FROM local_runtime_token_usage u
                 LEFT JOIN local_runtime_sessions s ON s.session_id = u.session_id
                 ORDER BY u.ts",
            )
            .map_err(|e| format!("mcode: {e}"))?;

        let mut rows = stmt.query([]).map_err(|e| format!("mcode: {e}"))?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("mcode: {e}"))? {
            let id: i64 = row.get(0).unwrap_or_default();
            let session_id: String = row.get(1).unwrap_or_default();
            let agent_name: String = row.get(2).unwrap_or_default();
            let framework: String = row.get(3).unwrap_or_default();
            let raw_model: String = row.get(4).unwrap_or_default();
            let ts: i64 = row.get(5).unwrap_or(0);
            let input: i64 = row.get(6).unwrap_or(0);
            let output: i64 = row.get(7).unwrap_or(0);
            let reasoning: i64 = row.get(8).unwrap_or(0);
            let cache_read: i64 = row.get(9).unwrap_or(0);
            let cache_write: i64 = row.get(10).unwrap_or(0);
            let cost: Option<f64> = row.get(11).unwrap_or(None);
            let workspace: Option<String> = row.get(12).unwrap_or(None);

            if input + output + reasoning + cache_read + cache_write == 0 {
                continue;
            }
            let (provider, model) = split_model(&raw_model);
            records.push(UsageRecord {
                key: format!("mcode:{id}"),
                agent: Agent::Mcode,
                session_id,
                project: workspace.unwrap_or_default(),
                model,
                provider,
                agent_name: if agent_name.is_empty() { framework } else { agent_name },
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
