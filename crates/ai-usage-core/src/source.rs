//! The units of work an agent has, and the trait every collector implements.
//!
//! This is the contract between the adapters that read the agents and the cache
//! that keeps what they found. The cache knows what a unit is and how to read
//! it, and not which agent it belongs to, so the collectors can be written and
//! changed without touching it.

use std::path::Path;

use crate::model::{Agent, UsageRecord};

/// A file or database a collector reads, identified so the cache can tell what changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceUnit {
    pub id: String,
    pub mtime: i64,
    pub size: i64,
}

impl SourceUnit {
    pub fn of(path: &Path) -> Option<SourceUnit> {
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        Some(SourceUnit {
            id: path.to_string_lossy().into_owned(),
            mtime,
            size: meta.len() as i64,
        })
    }
}

/// Reads one agent's local data.
pub trait Collector {
    fn agent(&self) -> Agent;
    /// The files or databases to read, with the metadata the cache compares against.
    fn units(&self) -> Result<Vec<SourceUnit>, String>;
    /// Parse one unit into records.
    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String>;
}
