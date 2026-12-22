//! Collectors, cache and reporting for local AI agent usage statistics.
//!
//! The agents read are OpenCode, the DeepSeek Harness, minimax Code, Pi, Hermes,
//! Claude Code and Qwen Code. Each collector turns its agent's local files into
//! `UsageRecord`s, which are cached in a local SQLite database and aggregated into a
//! `Report`.
//!
//! # The layers
//!
//! The modules sit in layers, and a layer only knows the ones below it:
//!
//! ```text
//! model, fmt, zstd   the data and how it is written down
//! source             the units of work and the trait of a collector
//! agents, pricing    the configuration and the prices
//! paths              where every file of every agent is
//! sources, remote    the adapters that read the agents and pull the machines
//! store              the cache of what the adapters found
//! report             the numbers that come out of the cache
//! export             the report as text and as files
//! this module        the facade that puts it all together
//! ```
//!
//! The front ends (the command line and the window) only use this module, so the
//! layers below can be changed without touching them.

pub mod agents;
pub mod export;
pub mod fmt;
pub mod model;
pub mod paths;
pub mod pricing;
pub mod remote;
pub mod report;
pub mod source;
pub mod sources;
pub mod store;
pub mod zstd;

// The types the front ends work with, so they can be used without knowing
// which module of the core holds them.
pub use crate::agents::AgentConfig;
pub use crate::export::{records_csv, report_csv, report_json, summary};
pub use crate::fmt::{fmt_cost, fmt_tokens};
pub use crate::model::Agent;
pub use crate::paths::Paths;
pub use crate::remote::{RemoteConfig, RemoteMachine};
pub use crate::report::Report;
pub use crate::store::{now_millis, Filter, SyncReport};

use crate::pricing::PriceBook;
use crate::store::Store;

/// Opens the cache, re-reads what changed and returns the report.
pub fn collect_and_report(paths: &Paths, filter: &Filter) -> Result<(Report, SyncReport), String> {
    collect_and_report_host(paths, filter, store::LOCAL_HOST)
}

/// Opens the cache, re-reads what changed, tagging records with `host`.
pub fn collect_and_report_host(paths: &Paths, filter: &Filter, host: &str) -> Result<(Report, SyncReport), String> {
    let mut store = Store::open(&paths.cache_db)?;
    let sync = store.sync_host(&sources::all(paths), host)?;
    let records = store.records(filter)?;
    let book = PriceBook::load(&paths.price_books());
    Ok((report::build(&records, &book), sync))
}

/// The report for what is already cached, without re-reading the agents.
pub fn report_from_cache(paths: &Paths, filter: &Filter) -> Result<Report, String> {
    let store = Store::open(&paths.cache_db)?;
    let records = store.report_records(filter)?;
    let book = PriceBook::load(&paths.price_books());
    Ok(report::build(&records, &book))
}

/// The records that are cached, for the machines and the time the filter names.
pub fn cached_records(paths: &Paths, filter: &Filter) -> Result<Vec<model::UsageRecord>, String> {
    let store = Store::open(&paths.cache_db)?;
    store.records(filter)
}

/// The tokens that are cached per agent, for the machines and the time the filter
/// names.
pub fn cached_agent_totals(
    paths: &Paths,
    filter: &Filter,
) -> Result<Vec<(Agent, i64)>, String> {
    let store = Store::open(&paths.cache_db)?;
    store.agent_totals(filter)
}

/// The hosts that have records in the cache.
pub fn cached_hosts(paths: &Paths) -> Result<Vec<String>, String> {
    let store = Store::open(&paths.cache_db)?;
    store.hosts()
}

/// Drops the rows of one machine from the cache, so a machine that is gone
/// leaves nothing behind in the totals.
pub fn delete_host(paths: &Paths, host: &str) -> Result<usize, String> {
    let store = Store::open(&paths.cache_db)?;
    store.delete_host(host)
}

/// Pulls a remote machine's files and reads the mirror, tagging the rows with its name.
pub fn sync_remote(
    machine: &remote::RemoteMachine,
    filter: &Filter,
    agents: &crate::agents::AgentConfig,
) -> Result<(remote::SyncReport, Report, SyncReport), String> {
    let sync = remote::sync(machine, agents)?;
    let (report, scanned) =
        collect_and_report_host(&remote::mirrored_paths(machine), filter, &machine.name)?;
    Ok((sync, report, scanned))
}
