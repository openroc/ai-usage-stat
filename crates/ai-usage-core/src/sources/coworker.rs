//! Coworker: `%APPDATA%\coworker\coworker.db`.
//!
//! The audit trail of the agent holds one row per request with the tokens it
//! used. The model it used sits in the arguments of the row, as `provider:model`.
//!
//! The timestamps are written without a zone, so they are read as local time.

use std::path::PathBuf;

use chrono::{Local, NaiveDateTime, TimeZone};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;

pub struct Coworker {
    db: PathBuf,
}

impl Coworker {
    pub fn new(db: PathBuf) -> Coworker {
        Coworker { db }
    }
}

impl Collector for Coworker {
    fn agent(&self) -> Agent {
        Agent::Coworker
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        match SourceUnit::of(&self.db) {
            Some(unit) => Ok(vec![unit]),
            None => Ok(Vec::new()),
        }
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let conn = Connection::open_with_flags(&unit.id, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("coworker: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, timestamp, session_id, workspace, args,
                        tokens_in, tokens_out, cache_read, cache_write
                 FROM audit_events WHERE stage = 'usage' ORDER BY id",
            )
            .map_err(|e| format!("coworker: {e}"))?;

        let mut rows = stmt.query([]).map_err(|e| format!("coworker: {e}"))?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("coworker: {e}"))? {
            let id: i64 = row.get(0).unwrap_or_default();
            let timestamp: String = row.get(1).unwrap_or_default();
            let session_id: String = row.get(2).unwrap_or_default();
            let workspace: String = row.get(3).unwrap_or_default();
            let args: String = row.get(4).unwrap_or_default();
            let input: i64 = row.get(5).unwrap_or(0);
            let output: i64 = row.get(6).unwrap_or(0);
            let cache_read: i64 = row.get(7).unwrap_or(0);
            let cache_write: i64 = row.get(8).unwrap_or(0);

            if input + output + cache_read + cache_write == 0 {
                continue;
            }
            // The model is in the arguments of the row, as `provider:model`.
            let args: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
            let raw_model = args["model"].as_str().unwrap_or_default();
            let (provider, model) = split_model(raw_model);
            records.push(UsageRecord {
                key: format!("coworker:{id}"),
                agent: Agent::Coworker,
                session_id,
                project: workspace,
                model,
                provider,
                agent_name: String::new(),
                ts: parse_stamp(&timestamp),
                input,
                output,
                reasoning: 0,
                cache_read,
                cache_write,
                cost_usd: None,
                host: "local".to_string(),
                source_unit: unit.id.clone(),
            });
        }
        Ok(records)
    }
}

/// Splits `provider:model`, as the audit trail writes it.
fn split_model(model: &str) -> (String, String) {
    match model.split_once(':') {
        Some((provider, rest)) => (provider.to_string(), rest.to_string()),
        None => (String::new(), model.to_string()),
    }
}

/// `2026-12-19 16:42:39` carries no zone, so it is read as local time.
fn parse_stamp(s: &str) -> i64 {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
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
        let ms = parse_stamp("2026-12-19 16:42:39");
        let back = Local.timestamp_millis_opt(ms).single().unwrap();
        assert_eq!(back.format("%Y-%m-%d %H:%M:%S").to_string(), "2026-12-19 16:42:39");
    }
}
