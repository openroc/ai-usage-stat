//! minimax Code: `~/.minimax/v2/sqlite/runtime-state.sqlite`.
//!
//! The older `~/.minimax/sqlite.db` holds the same kind of table from an earlier
//! version of the runtime. Its sessions are not in the newer database, so it is
//! read as well and its rows keep their own key.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};

use crate::model::{Agent, UsageRecord};
use crate::paths::SourceUnit;
use crate::sources::{Collector, split_model};

/// One database with a usage table.
struct McodeDb {
    path: PathBuf,
    table: &'static str,
}

pub struct Mcode {
    dbs: Vec<McodeDb>,
}

impl Mcode {
    pub fn new(db: PathBuf, older_db: PathBuf) -> Mcode {
        Mcode {
            dbs: vec![
                McodeDb {
                    path: db,
                    table: "local_runtime_token_usage",
                },
                McodeDb {
                    path: older_db,
                    table: "token_usage",
                },
            ],
        }
    }
}

impl Collector for Mcode {
    fn agent(&self) -> Agent {
        Agent::Mcode
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        for db in &self.dbs {
            if let Some(unit) = SourceUnit::of(&db.path) {
                units.push(unit);
            }
        }
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let Some(db) = self.dbs.iter().find(|db| db.path == unit.id) else {
            return Ok(Vec::new());
        };
        let conn = Connection::open_with_flags(&unit.id, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("mcode: {e}"))?;
        // The newer runtime keeps the workspace of a session in its own table, the
        // older one in the sessions table. Both have the same columns.
        let sql = format!(
            "SELECT u.id, u.session_id, u.agent_name, u.framework_type, u.model, u.ts,
                    u.input_tokens, u.output_tokens, u.reasoning_tokens,
                    u.cache_read_tokens, u.cache_write_tokens, u.cost_usd,
                    s.workspace_dir
             FROM {} u
             LEFT JOIN {} s ON s.session_id = u.session_id
             ORDER BY u.ts",
            db.table,
            if db.table == "token_usage" {
                "sessions"
            } else {
                "local_runtime_sessions"
            }
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("mcode: {e}"))?;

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
                // The two databases number their rows on their own, so the table
                // is part of the key.
                key: format!("mcode:{}:{id}", db.table),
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
