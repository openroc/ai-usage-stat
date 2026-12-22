//! The local SQLite cache. Every collector's units are tracked by path, size and
//! modification time, so a re-scan only re-reads what changed.

use std::path::Path;

use rusqlite::{Connection, params};

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;

/// Bump this when a collector reads a file differently, so the cached rows are dropped
/// instead of being mixed with rows that mean something else.
const SCHEMA_VERSION: &str = "9";

/// The host name the rows of this machine carry. No other machine may take it,
/// so the rows of the two can never be mixed up.
pub const LOCAL_HOST: &str = "local";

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

    /// Folds the report of another scan into this one, so a scan of several
    /// machines is told about as one.
    pub fn merge(&mut self, other: SyncReport) {
        for entry in other.per_agent {
            match self.per_agent.iter_mut().find(|a| a.agent == entry.agent) {
                Some(known) => {
                    known.units_total += entry.units_total;
                    known.units_scanned += entry.units_scanned;
                    known.rows += entry.rows;
                    known.errors.extend(entry.errors);
                }
                None => self.per_agent.push(entry),
            }
        }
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
                source_unit TEXT NOT NULL,
                host        TEXT NOT NULL DEFAULT 'local'
             );
             CREATE INDEX IF NOT EXISTS usage_ts ON usage(ts);
             CREATE INDEX IF NOT EXISTS usage_unit ON usage(source_unit);
             CREATE INDEX IF NOT EXISTS usage_agent ON usage(agent);
             CREATE INDEX IF NOT EXISTS usage_host ON usage(host);
             CREATE TABLE IF NOT EXISTS units (
                id         TEXT NOT NULL,
                agent      TEXT NOT NULL,
                mtime      INTEGER NOT NULL,
                size       INTEGER NOT NULL,
                rows       INTEGER NOT NULL,
                scanned_at INTEGER NOT NULL,
                host       TEXT NOT NULL DEFAULT 'local',
                PRIMARY KEY (id, host)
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
        self.sync_host(collectors, LOCAL_HOST)
    }

    /// Re-reads every collector's units for `host`, tagging stored records with that host.
    pub fn sync_host(&mut self, collectors: &[Box<dyn Collector>], host: &str) -> Result<SyncReport, String> {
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
                match self.needs_scan(unit, host) {
                    Ok(false) => continue,
                    Ok(true) => {}
                    Err(e) => {
                        entry.errors.push(e);
                        continue;
                    }
                }
                match collector.read(unit) {
                    Ok(mut records) => {
                        for r in &mut records {
                            r.host = host.to_string();
                            // The key is what the cache tells rows apart by, so the
                            // machine is part of it: two machines that write the
                            // same message keep two rows.
                            r.key = format!("{host}::{}", r.key);
                        }
                        let rows = self.replace_unit(unit, &records, host)?;
                        entry.units_scanned += 1;
                        entry.rows += rows;
                    }
                    Err(e) => entry.errors.push(format!("{}: {e}", unit.id)),
                }
            }
            // An agent can have more than one collector, one for each of its
            // paths. They are counted as the one agent they are.
            report.merge(SyncReport {
                per_agent: vec![entry],
            });
        }
        Ok(report)
    }

    /// Whether the unit changed since it was last read on this host.
    fn needs_scan(&self, unit: &SourceUnit, host: &str) -> Result<bool, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT mtime, size FROM units WHERE id = ?1 AND host = ?2")
            .map_err(|e| format!("{e}"))?;
        let mut rows = stmt.query(params![unit.id, host]).map_err(|e| format!("{e}"))?;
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
    fn replace_unit(&mut self, unit: &SourceUnit, records: &[UsageRecord], host: &str) -> Result<usize, String> {
        let unit_id = &unit.id;
        let tx = self.conn.transaction().map_err(|e| format!("{e}"))?;
        tx.execute(
            "DELETE FROM usage WHERE source_unit = ?1 AND host = ?2",
            params![unit_id, host],
        )
        .map_err(|e| format!("{e}"))?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT OR REPLACE INTO usage
                        (key, agent, session_id, project, model, provider, agent_name, ts,
                         input, output, reasoning, cache_read, cache_write, cost_usd, source_unit, host)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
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
                    host,
                ])
                .map_err(|e| format!("insert: {e}"))?;
            }
        }
        tx.execute(
            "INSERT INTO units (id, agent, mtime, size, rows, scanned_at, host)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id, host) DO UPDATE SET agent = ?2, mtime = ?3, size = ?4, rows = ?5, scanned_at = ?6",
            params![
                unit_id,
                records.first().map(|r| r.agent.as_str()).unwrap_or_default(),
                unit.mtime,
                unit.size,
                records.len() as i64,
                now_millis(),
                host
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
                    input, output, reasoning, cache_read, cache_write, cost_usd, source_unit, host
             FROM usage WHERE 1 = 1",
        );
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(agents) = &filter.agents {
            // An empty list is not every agent, it is no agent at all.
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
        if let Some(since) = filter.since {
            sql.push_str(&format!(" AND ts >= ?{}", args.len() + 1));
            args.push(Box::new(since));
        }
        if let Some(until) = filter.until {
            sql.push_str(&format!(" AND ts <= ?{}", args.len() + 1));
            args.push(Box::new(until));
        }
        if let Some(hosts) = &filter.hosts
            && !hosts.is_empty()
        {
            sql.push_str(" AND host IN (");
            for (i, h) in hosts.iter().enumerate() {
                if i > 0 {
                    sql.push(',');
                }
                sql.push_str(&format!("?{}", args.len() + 1));
                args.push(Box::new(h.clone()));
            }
            sql.push(')');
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
                host: row.get(15).unwrap_or_else(|_| "local".to_string()),
            });
        }
        Ok(out)
    }

    /// The records the report needs, without the columns it does not read.
    ///
    /// The key, the agent's own name and the file the record came from are long
    /// strings that the report never looks at, and building them for every record
    /// of a big cache costs more than the rest of the report put together.
    pub fn report_records(&self, filter: &Filter) -> Result<Vec<UsageRecord>, String> {
        let mut sql = String::from(
            "SELECT agent, session_id, project, model, provider, ts,
                    input, output, reasoning, cache_read, cache_write, cost_usd, host
             FROM usage WHERE 1 = 1",
        );
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(agents) = &filter.agents {
            // An empty list is not every agent, it is no agent at all.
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
        if let Some(since) = filter.since {
            sql.push_str(&format!(" AND ts >= ?{}", args.len() + 1));
            args.push(Box::new(since));
        }
        if let Some(until) = filter.until {
            sql.push_str(&format!(" AND ts <= ?{}", args.len() + 1));
            args.push(Box::new(until));
        }
        if let Some(hosts) = &filter.hosts
            && !hosts.is_empty()
        {
            sql.push_str(" AND host IN (");
            for (i, h) in hosts.iter().enumerate() {
                if i > 0 {
                    sql.push(',');
                }
                sql.push_str(&format!("?{}", args.len() + 1));
                args.push(Box::new(h.clone()));
            }
            sql.push(')');
        }
        sql.push_str(" ORDER BY ts");

        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("{e}"))?;
        let params: Vec<&dyn rusqlite::ToSql> = args.iter().map(|a| a.as_ref()).collect();
        let mut rows = stmt.query(params.as_slice()).map_err(|e| format!("{e}"))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("{e}"))? {
            let agent_str: String = row.get(0).unwrap_or_default();
            out.push(UsageRecord {
                key: String::new(),
                agent: Agent::parse(&agent_str).unwrap_or(Agent::OpenCode),
                session_id: row.get(1).unwrap_or_default(),
                project: row.get(2).unwrap_or_default(),
                model: row.get(3).unwrap_or_default(),
                provider: row.get(4).unwrap_or_default(),
                agent_name: String::new(),
                ts: row.get(5).unwrap_or(0),
                input: row.get(6).unwrap_or(0),
                output: row.get(7).unwrap_or(0),
                reasoning: row.get(8).unwrap_or(0),
                cache_read: row.get(9).unwrap_or(0),
                cache_write: row.get(10).unwrap_or(0),
                cost_usd: row.get(11).unwrap_or(None),
                source_unit: String::new(),
                host: row.get(12).unwrap_or_else(|_| "local".to_string()),
            });
        }
        Ok(out)
    }

    /// The hosts that have records in the cache.
    pub fn hosts(&self) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT host FROM usage ORDER BY host")
            .map_err(|e| format!("{e}"))?;
        let mut rows = stmt.query([]).map_err(|e| format!("{e}"))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("{e}"))? {
            out.push(row.get::<_, String>(0).unwrap_or_default());
        }
        Ok(out)
    }

    /// Drops the rows of one machine, so a machine that is gone leaves nothing
    /// behind in the totals.
    pub fn delete_host(&self, host: &str) -> Result<usize, String> {
        self.conn
            .execute("DELETE FROM usage WHERE host = ?1", params![host])
            .map_err(|e| format!("{e}"))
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

    /// The tokens that are cached per agent.
    ///
    /// The agent filter is left out on purpose: the sidebar lists every agent that
    /// has something to show, so a machine that never ran one agent does not list
    /// it, and an agent that is switched off still says what it would add.
    pub fn agent_totals(&self, filter: &Filter) -> Result<Vec<(Agent, i64)>, String> {
        let mut sql = String::from(
            "SELECT agent, SUM(input + output + reasoning + cache_read + cache_write)
             FROM usage WHERE 1 = 1",
        );
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(since) = filter.since {
            sql.push_str(&format!(" AND ts >= ?{}", args.len() + 1));
            args.push(Box::new(since));
        }
        if let Some(until) = filter.until {
            sql.push_str(&format!(" AND ts <= ?{}", args.len() + 1));
            args.push(Box::new(until));
        }
        if let Some(hosts) = &filter.hosts
            && !hosts.is_empty()
        {
            sql.push_str(" AND host IN (");
            for (i, h) in hosts.iter().enumerate() {
                if i > 0 {
                    sql.push(',');
                }
                sql.push_str(&format!("?{}", args.len() + 1));
                args.push(Box::new(h.clone()));
            }
            sql.push(')');
        }
        sql.push_str(" GROUP BY agent ORDER BY agent");

        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("{e}"))?;
        let params: Vec<&dyn rusqlite::ToSql> = args.iter().map(|a| a.as_ref()).collect();
        let mut rows = stmt.query(params.as_slice()).map_err(|e| format!("{e}"))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("{e}"))? {
            let agent: String = row.get(0).unwrap_or_default();
            let tokens: i64 = row.get(1).unwrap_or(0);
            out.push((Agent::parse(&agent).unwrap_or(Agent::OpenCode), tokens));
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub agents: Option<Vec<Agent>>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub hosts: Option<Vec<String>>,
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SourceUnit;

    /// A collector that always reports the same unit with one record in it.
    struct Stub {
        unit: SourceUnit,
    }

    impl Collector for Stub {
        fn agent(&self) -> Agent {
            Agent::ClaudeCode
        }

        fn units(&self) -> Result<Vec<SourceUnit>, String> {
            Ok(vec![self.unit.clone()])
        }

        fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
            Ok(vec![UsageRecord {
                key: format!("claude:{}", unit.id),
                agent: Agent::ClaudeCode,
                session_id: "s1".to_string(),
                project: "C:/work".to_string(),
                model: "m1".to_string(),
                provider: String::new(),
                agent_name: String::new(),
                ts: 1,
                input: 10,
                output: 5,
                reasoning: 0,
                cache_read: 0,
                cache_write: 0,
                cost_usd: None,
                source_unit: unit.id.clone(),
                host: "local".to_string(),
            }])
        }
    }

    fn temp_store(name: &str) -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ai-usage-store-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("cache.db");
        (Store::open(&path).expect("store"), path)
    }

    #[test]
    fn two_machines_keep_their_own_rows() {
        let (mut store, path) = temp_store("rows");
        let unit = SourceUnit {
            id: "C:/mirror/.claude/a.jsonl".to_string(),
            mtime: 1,
            size: 1,
        };
        store.sync_host(&[Box::new(Stub { unit: unit.clone() })], "local").expect("local");
        store
            .sync_host(&[Box::new(Stub { unit: unit.clone() })], "mac13")
            .expect("mac13");

        // The same file read for two machines stays two sets of rows.
        assert_eq!(store.records(&Filter::default()).unwrap().len(), 2);
        assert_eq!(
            store.hosts().unwrap(),
            vec!["local".to_string(), "mac13".to_string()]
        );

        let mac13 = store
            .records(&Filter {
                hosts: Some(vec!["mac13".to_string()]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(mac13.len(), 1);
        assert_eq!(mac13[0].host, "mac13");

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_rescan_of_one_machine_leaves_the_other_alone() {
        let (mut store, path) = temp_store("rescan");
        let unit = SourceUnit {
            id: "C:/mirror/.claude/a.jsonl".to_string(),
            mtime: 1,
            size: 1,
        };
        store.sync_host(&[Box::new(Stub { unit: unit.clone() })], "local").expect("local");
        store
            .sync_host(&[Box::new(Stub { unit: unit.clone() })], "mac13")
            .expect("mac13");

        // The file changed, so the machine is read again, and only its rows are replaced.
        let changed = SourceUnit { mtime: 2, ..unit.clone() };
        store.sync_host(&[Box::new(Stub { unit: changed })], "mac13").expect("mac13");

        let rows = store.records(&Filter::default()).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.iter().filter(|r| r.host == "local").count(), 1);
        assert_eq!(rows.iter().filter(|r| r.host == "mac13").count(), 1);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// The tokens per agent follow the machine and the time, and not the agent
    /// filter, so the sidebar can list every agent that has something to show.
    #[test]
    fn the_agent_totals_follow_the_machine() {
        let (mut store, path) = temp_store("totals");
        let unit = SourceUnit {
            id: "C:/mirror/.claude/a.jsonl".to_string(),
            mtime: 1,
            size: 1,
        };
        store.sync_host(&[Box::new(Stub { unit: unit.clone() })], "local").expect("local");
        store
            .sync_host(&[Box::new(Stub { unit: unit.clone() })], "mac13")
            .expect("mac13");

        // Both machines have the one agent of the stub, so the totals of all of
        // them are both of them.
        assert_eq!(
            store.agent_totals(&Filter::default()).unwrap(),
            vec![(Agent::ClaudeCode, 30)]
        );
        assert_eq!(
            store
                .agent_totals(&Filter {
                    hosts: Some(vec!["mac13".to_string()]),
                    ..Default::default()
                })
                .unwrap(),
            vec![(Agent::ClaudeCode, 15)]
        );
        // A machine that has nothing is not listed at all.
        assert!(store
            .agent_totals(&Filter {
                hosts: Some(vec!["other".to_string()]),
                ..Default::default()
            })
            .unwrap()
            .is_empty());

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A machine that is gone leaves nothing behind in the cache.
    #[test]
    fn the_rows_of_a_gone_machine_are_dropped() {
        let (mut store, path) = temp_store("gone");
        let unit = SourceUnit {
            id: "C:/mirror/.claude/a.jsonl".to_string(),
            mtime: 1,
            size: 1,
        };
        store.sync_host(&[Box::new(Stub { unit: unit.clone() })], "local").expect("local");
        store
            .sync_host(&[Box::new(Stub { unit: unit.clone() })], "mac13")
            .expect("mac13");

        assert_eq!(store.delete_host("mac13").expect("delete"), 1);
        assert_eq!(store.hosts().unwrap(), vec!["local".to_string()]);
        assert_eq!(store.records(&Filter::default()).unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A filter with no agent at all shows nothing, not everything.
    #[test]
    fn an_empty_agent_list_shows_nothing() {
        let (mut store, path) = temp_store("empty-agents");
        let unit = SourceUnit {
            id: "C:/mirror/.claude/a.jsonl".to_string(),
            mtime: 1,
            size: 1,
        };
        store.sync_host(&[Box::new(Stub { unit })], "local").expect("local");

        let filter = Filter {
            agents: Some(Vec::new()),
            ..Default::default()
        };
        assert!(store.records(&filter).unwrap().is_empty());
        assert!(store.report_records(&filter).unwrap().is_empty());
        // Without a filter at all the rows are there.
        assert_eq!(store.records(&Filter::default()).unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// An agent with more than one path is one agent in the report of the scan.
    #[test]
    fn one_agent_with_two_paths_is_counted_once() {
        let (mut store, path) = temp_store("two-paths");
        let first = SourceUnit {
            id: "C:/mirror/.claude/a.jsonl".to_string(),
            mtime: 1,
            size: 1,
        };
        let second = SourceUnit {
            id: "C:/mirror/.claude/b.jsonl".to_string(),
            mtime: 1,
            size: 1,
        };
        let report = store
            .sync_host(
                &[
                    Box::new(Stub { unit: first }),
                    Box::new(Stub { unit: second }),
                ],
                "local",
            )
            .expect("local");

        assert_eq!(report.per_agent.len(), 1);
        assert_eq!(report.per_agent[0].agent, Agent::ClaudeCode);
        assert_eq!(report.per_agent[0].units_total, 2);
        assert_eq!(report.per_agent[0].units_scanned, 2);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
