//! The local SQLite cache. Every collector's units are tracked by path, size and
//! modification time, so a re-scan only re-reads what changed.

use std::path::Path;

use rusqlite::{Connection, params};

use crate::model::{Agent, UsageRecord};
use crate::paths::SourceUnit;
use crate::sources::Collector;

/// Bump this when a collector reads a file differently, so the cached rows are dropped
/// instead of being mixed with rows that mean something else.
const SCHEMA_VERSION: &str = "3";

pub struct Store {
    conn: Connection,
}

#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub per_agent: Vec<AgentSync>,
}

#[derive(Clone, Debug)]
pub struct AgentSync {
    pub agent: Agent,
    pub units_total: usize,
    pub units_scanned: usize,
    pub rows: usize,
    pub errors: Vec<String>,
}

impl SyncReport {
    pub fn total_rows(&self) -> usize {
        self.per_agent.iter().map(|a| a.rows).sum()
    }
}

impl Store {
    pub fn open(path: &Path) -> Result<Store, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("cache dir: {e}"))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("cache open: {e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS meta (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
             );",
        )
        .map_err(|e| format!("cache schema: {e}"))?;

        // A collector that reads a file differently changes what the old rows mean, so
        // they are dropped rather than mixed with the new ones.
        let stored: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .ok();
        if stored.as_deref() != Some(SCHEMA_VERSION) {
            conn.execute_batch("DROP TABLE IF EXISTS usage; DROP TABLE IF EXISTS units;")
                .map_err(|e| format!("cache reset: {e}"))?;
        }

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS usage (
                key         TEXT PRIMARY KEY,
                agent       TEXT NOT NULL,
                session_id  TEXT NOT NULL,
                project     TEXT NOT NULL,
                model       TEXT NOT NULL,
                provider    TEXT NOT NULL,
                agent_name  TEXT NOT NULL,
                ts          INTEGER NOT NULL,
                input       INTEGER NOT NULL,
                output      INTEGER NOT NULL,
                reasoning   INTEGER NOT NULL,
                cache_read  INTEGER NOT NULL,
                cache_write INTEGER NOT NULL,
                cost_usd    REAL,
                source_unit TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS usage_ts ON usage(ts);
             CREATE INDEX IF NOT EXISTS usage_unit ON usage(source_unit);
             CREATE INDEX IF NOT EXISTS usage_agent ON usage(agent);
             CREATE TABLE IF NOT EXISTS units (
                id         TEXT PRIMARY KEY,
                agent      TEXT NOT NULL,
                mtime      INTEGER NOT NULL,
                size       INTEGER NOT NULL,
                rows       INTEGER NOT NULL,
                scanned_at INTEGER NOT NULL
             );",
        )
        .map_err(|e| format!("cache schema: {e}"))?;
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', ?1)",
            params![SCHEMA_VERSION],
        )
        .map_err(|e| format!("cache version: {e}"))?;
        Ok(Store { conn })
    }

    /// Re-reads every collector's units whose file changed since the last scan.
    pub fn sync(&mut self, collectors: &[Box<dyn Collector>]) -> Result<SyncReport, String> {
        let mut report = SyncReport::default();
        for collector in collectors {
            let agent = collector.agent();
            let mut entry = AgentSync {
                agent,
                units_total: 0,
                units_scanned: 0,
                rows: 0,
                errors: Vec::new(),
            };
            let units = collector.units().unwrap_or_else(|e| {
                entry.errors.push(e);
                Vec::new()
            });
            entry.units_total = units.len();
            for unit in &units {
                match self.needs_scan(unit) {
                    Ok(false) => continue,
                    Ok(true) => {}
                    Err(e) => {
                        entry.errors.push(e);
                        continue;
                    }
                }
                match collector.read(unit) {
                    Ok(records) => {
                        let rows = self.replace_unit(unit, &records)?;
                        entry.units_scanned += 1;
                        entry.rows += rows;
                    }
                    Err(e) => entry.errors.push(format!("{}: {e}", unit.id)),
                }
            }
            report.per_agent.push(entry);
        }
        Ok(report)
    }

    fn needs_scan(&self, unit: &SourceUnit) -> Result<bool, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT mtime, size FROM units WHERE id = ?1")
            .map_err(|e| format!("{e}"))?;
        let mut rows = stmt.query(params![unit.id]).map_err(|e| format!("{e}"))?;
        match rows.next().map_err(|e| format!("{e}"))? {
            None => Ok(true),
            Some(row) => {
                let mtime: i64 = row.get(0).unwrap_or(-1);
                let size: i64 = row.get(1).unwrap_or(-1);
                Ok(mtime != unit.mtime || size != unit.size)
            }
        }
    }

    /// Replaces everything read from one unit and returns how many rows are stored.
    fn replace_unit(&mut self, unit: &SourceUnit, records: &[UsageRecord]) -> Result<usize, String> {
        let unit_id = &unit.id;
        let tx = self.conn.transaction().map_err(|e| format!("{e}"))?;
        tx.execute("DELETE FROM usage WHERE source_unit = ?1", params![unit_id])
            .map_err(|e| format!("{e}"))?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT OR REPLACE INTO usage
                        (key, agent, session_id, project, model, provider, agent_name, ts,
                         input, output, reasoning, cache_read, cache_write, cost_usd, source_unit)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                )
                .map_err(|e| format!("{e}"))?;
            for r in records {
                stmt.execute(params![
                    r.key,
                    r.agent.as_str(),
                    r.session_id,
                    r.project,
                    r.model,
                    r.provider,
                    r.agent_name,
                    r.ts,
                    r.input,
                    r.output,
                    r.reasoning,
                    r.cache_read,
                    r.cache_write,
                    r.cost_usd,
                    r.source_unit,
                ])
                .map_err(|e| format!("insert: {e}"))?;
            }
        }
        tx.execute(
            "INSERT INTO units (id, agent, mtime, size, rows, scanned_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET agent = ?2, mtime = ?3, size = ?4, rows = ?5, scanned_at = ?6",
            params![
                unit_id,
                records.first().map(|r| r.agent.as_str()).unwrap_or_default(),
                unit.mtime,
                unit.size,
                records.len() as i64,
                now_millis()
            ],
        )
        .map_err(|e| format!("{e}"))?;
        tx.commit().map_err(|e| format!("{e}"))?;
        Ok(records.len())
    }

    /// Every cached record, optionally narrowed by agent and time window.
    pub fn records(&self, filter: &Filter) -> Result<Vec<UsageRecord>, String> {
        let mut sql = String::from(
            "SELECT key, agent, session_id, project, model, provider, agent_name, ts,
                    input, output, reasoning, cache_read, cache_write, cost_usd, source_unit
             FROM usage WHERE 1 = 1",
        );
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(agents) = &filter.agents {
            if !agents.is_empty() {
                sql.push_str(" AND agent IN (");
                for (i, a) in agents.iter().enumerate() {
                    if i > 0 {
                        sql.push(',');
                    }
                    sql.push_str(&format!("?{}", args.len() + 1));
                    args.push(Box::new(a.as_str().to_string()));
                }
                sql.push(')');
            }
        }
        if let Some(since) = filter.since {
            sql.push_str(&format!(" AND ts >= ?{}", args.len() + 1));
            args.push(Box::new(since));
        }
        if let Some(until) = filter.until {
            sql.push_str(&format!(" AND ts <= ?{}", args.len() + 1));
            args.push(Box::new(until));
        }
        sql.push_str(" ORDER BY ts");

        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("{e}"))?;
        let params: Vec<&dyn rusqlite::ToSql> = args.iter().map(|a| a.as_ref()).collect();
        let mut rows = stmt.query(params.as_slice()).map_err(|e| format!("{e}"))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("{e}"))? {
            let agent_str: String = row.get(1).unwrap_or_default();
            out.push(UsageRecord {
                key: row.get(0).unwrap_or_default(),
                agent: Agent::parse(&agent_str).unwrap_or(Agent::OpenCode),
                session_id: row.get(2).unwrap_or_default(),
                project: row.get(3).unwrap_or_default(),
                model: row.get(4).unwrap_or_default(),
                provider: row.get(5).unwrap_or_default(),
                agent_name: row.get(6).unwrap_or_default(),
                ts: row.get(7).unwrap_or(0),
                input: row.get(8).unwrap_or(0),
                output: row.get(9).unwrap_or(0),
                reasoning: row.get(10).unwrap_or(0),
                cache_read: row.get(11).unwrap_or(0),
                cache_write: row.get(12).unwrap_or(0),
                cost_usd: row.get(13).unwrap_or(None),
                source_unit: row.get(14).unwrap_or_default(),
            });
        }
        Ok(out)
    }

    /// How many records are cached per agent.
    pub fn counts(&self) -> Result<Vec<(Agent, usize)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT agent, COUNT(*) FROM usage GROUP BY agent")
            .map_err(|e| format!("{e}"))?;
        let mut rows = stmt.query([]).map_err(|e| format!("{e}"))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("{e}"))? {
            let agent: String = row.get(0).unwrap_or_default();
            let count: i64 = row.get(1).unwrap_or(0);
            out.push((Agent::parse(&agent).unwrap_or(Agent::OpenCode), count as usize));
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub agents: Option<Vec<Agent>>,
    pub since: Option<i64>,
    pub until: Option<i64>,
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
