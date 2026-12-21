//! One module per agent. Each collector lists the units of work it owns (files or
//! databases) and turns one unit into normalised records.

pub mod claude;
pub mod codewhale;
pub mod coworker;
pub mod deveco;
pub mod dsh;
pub mod hermes;
pub mod kun;
pub mod marvis;
pub mod mcode;
pub mod omp;
pub mod opencode;
pub mod pi;
pub mod qclaw;
pub mod qoder;
pub mod qwen;
pub mod roocode;

use std::path::Path;

use crate::model::{Agent, UsageRecord};
use crate::paths::{Paths, SourceUnit};


/// Reads one agent's local data.
pub trait Collector {
    fn agent(&self) -> Agent;
    /// The files or databases to read, with the metadata the cache compares against.
    fn units(&self) -> Result<Vec<SourceUnit>, String>;
    /// Parse one unit into records.
    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String>;
}

pub fn all(paths: &Paths) -> Vec<Box<dyn Collector>> {
    vec![
        Box::new(opencode::OpenCode::new(paths.opencode_db.clone())),
        Box::new(dsh::Dsh::new(paths.dsh_sessions.clone())),
        Box::new(mcode::Mcode::new(
            paths.mcode_db.clone(),
            paths.mcode_older_db.clone(),
        )),
        Box::new(pi::Pi::new(paths.pi_sessions.clone())),
        Box::new(hermes::Hermes::new(
            paths.hermes_db.clone(),
            paths.hermes_profiles.clone(),
        )),
        Box::new(claude::ClaudeLike::new(
            Agent::ClaudeCode,
            paths.claude_projects.clone(),
            "claude",
        )),
        Box::new(claude::ClaudeLike::new(
            Agent::OpenClaude,
            paths.openclaude_projects.clone(),
            "openclaude",
        )),
        Box::new(qwen::QwenCode::new(paths.qwen_projects.clone())),
        Box::new(qclaw::QClaw::new(paths.qclaw_agents.clone())),
        Box::new(codewhale::CodeWhale::new(paths.codewhale_sessions.clone())),
        Box::new(marvis::Marvis::new(paths.marvis_db.clone())),
        Box::new(kun::Kun::new(paths.kun_db.clone())),
        Box::new(roocode::RooCode::new(paths.roocode_tasks.clone())),
        Box::new(coworker::Coworker::new(paths.coworker_db.clone())),
        Box::new(qoder::Qoder::new(paths.qoder_db.clone())),
        Box::new(omp::Omp::new(paths.omp_sessions.clone())),
        Box::new(deveco::Deveco::new(paths.deveco_db.clone())),
    ]
}

/// Every `.jsonl` file under a directory tree.
pub fn collect_jsonl_files(dir: &Path, out: &mut Vec<SourceUnit>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl_files(&path, out);
        } else if path.extension().map(|e| e == "jsonl").unwrap_or(false) {
            if let Some(unit) = SourceUnit::of(&path) {
                out.push(unit);
            }
        }
    }
}

/// Splits `provider/model`, as the minimax code runtime writes it.
pub fn split_model(model: &str) -> (String, String) {
    match model.split_once('/') {
        Some((provider, rest)) => (provider.to_string(), rest.to_string()),
        None => (String::new(), model.to_string()),
    }
}

/// Parses `2026-12-16T05:13:40.020Z` into epoch milliseconds.
pub fn parse_iso_millis(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp_millis())
}
