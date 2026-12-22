//! Marvis: `~/.marvis/database/data.db`.
//!
//! One row per model call: the model that served it and the tokens it used. The
//! input includes the cached tokens, so the cache read is taken out of the input
//! here, and the thinking tokens sit inside the output, so they are taken out of
//! it as well.
//!
//! The model names are the ones Marvis routes through (`main-auto`, `file-auto`,
//! `computer-auto`, ...), so no price book knows them and the records stay
//! unpriced.

use std::path::PathBuf;

use chrono::{Local, NaiveDateTime, TimeZone};
use rusqlite::{Connection, OpenFlags};

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;

pub struct Marvis {
    db: PathBuf,
}

impl Marvis {
    pub fn new(db: PathBuf) -> Marvis {
        Marvis { db }
    }
}

impl Collector for Marvis {
    fn agent(&self) -> Agent {
        Agent::Marvis
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        match SourceUnit::of(&self.db) {
            Some(unit) => Ok(vec![unit]),
            None => Ok(Vec::new()),
        }
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let conn = Connection::open_with_flags(&unit.id, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("marvis: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, conversation_id, model_id, input_tokens, output_tokens,
                        thinking_tokens, cached_tokens, created_at
                 FROM llm_token_usage ORDER BY id",
            )
            .map_err(|e| format!("marvis: {e}"))?;

        let mut rows = stmt.query([]).map_err(|e| format!("marvis: {e}"))?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("marvis: {e}"))? {
            let id: i64 = row.get(0).unwrap_or_default();
            let session_id: String = row.get(1).unwrap_or_default();
            let model: String = row.get(2).unwrap_or_default();
            let input_total: i64 = row.get(3).unwrap_or(0);
            let output_total: i64 = row.get(4).unwrap_or(0);
            let thinking: i64 = row.get(5).unwrap_or(0);
            let cached: i64 = row.get(6).unwrap_or(0);
            let created_at: String = row.get(7).unwrap_or_default();

            if input_total + output_total == 0 {
                continue;
            }
            records.push(UsageRecord {
                key: format!("marvis:{id}"),
                agent: Agent::Marvis,
                session_id,
                project: String::new(),
                model,
                provider: String::new(),
                agent_name: String::new(),
                ts: parse_stamp(&created_at),
                input: (input_total - cached).max(0),
                output: (output_total - thinking).max(0),
                reasoning: thinking,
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

/// `2026-06-12T21:48:03.186850` carries no zone. The app writes the local time, so
/// it is read as local time.
fn parse_stamp(s: &str) -> i64 {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
        .ok()
        .and_then(|d| Local.from_local_datetime(&d).single())
        .map(|d| d.timestamp_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_without_a_zone_is_read_as_local_time() {
        // The stamp is kept in milliseconds, so the microseconds are dropped.
        let ms = parse_stamp("2026-06-12T21:48:03.186850");
        let back = Local.timestamp_millis_opt(ms).single().unwrap();
        assert_eq!(
            back.format("%Y-%m-%dT%H:%M:%S%.3f").to_string(),
            "2026-06-12T21:48:03.186"
        );
    }
}
