//! Collectors, cache and reporting for local AI agent usage statistics.
//!
//! The agents read are OpenCode, the DeepSeek Harness, minimax Code, Pi, Hermes,
//! Claude Code and Qwen Code. Each collector turns its agent's local files into
//! `UsageRecord`s, which are cached in a local SQLite database and aggregated into a
//! `Report`.

pub mod export;
pub mod fmt;
pub mod model;
pub mod paths;
pub mod pricing;
pub mod report;
pub mod sources;
pub mod store;
pub mod zstd;

use crate::model::Agent;
use crate::paths::Paths;
use crate::pricing::PriceBook;
use crate::report::Report;
use crate::store::{Filter, Store, SyncReport};

/// Opens the cache, re-reads what changed and returns the report.
pub fn collect_and_report(paths: &Paths, filter: &Filter) -> Result<(Report, SyncReport), String> {
    let mut store = Store::open(&paths.cache_db)?;
    let sync = store.sync(&sources::all(paths))?;
    let records = store.records(filter)?;
    let book = PriceBook::load(&paths.price_books());
    Ok((report::build(&records, &book), sync))
}

/// The report for what is already cached, without re-reading the agents.
pub fn report_from_cache(paths: &Paths, filter: &Filter) -> Result<Report, String> {
    let store = Store::open(&paths.cache_db)?;
    let records = store.records(filter)?;
    let book = PriceBook::load(&paths.price_books());
    Ok(report::build(&records, &book))
}

/// A human readable summary, used by the CLI.
pub fn summary(report: &Report) -> String {
    let t = &report.totals;
    let mut out = String::new();
    out.push_str("AI agent usage\n");
    out.push_str(&format!(
        "  records {}  sessions {}  models {}\n",
        t.records,
        t.sessions,
        report.by_model.len()
    ));
    out.push_str(&format!(
        "  tokens  input {}  output {}  reasoning {}  cache read {}  cache write {}  total {}\n",
        t.input,
        t.output,
        t.reasoning,
        t.cache_read,
        t.cache_write,
        t.total_tokens()
    ));
    out.push_str(&format!(
        "  cost    reported ${:.4}  estimated ${:.4}  approx ${:.4}\n",
        t.reported_cost_usd, t.estimated_cost_usd, t.approx_cost_usd
    ));
    out.push_str(&format!(
        "          {} records priced, {} priced by model name, {} in a plan, {} unpriced\n",
        t.priced_records, t.model_only_records, t.included_records, t.unknown_records
    ));
    out.push('\n');
    out.push_str("by agent\n");
    for b in &report.by_agent {
        out.push_str(&format!(
            "  {:<16} {:>10} tokens  {:>5} records  ${:.4}\n",
            b.key,
            b.totals.total_tokens(),
            b.totals.records,
            b.totals.estimated_cost_usd + b.totals.approx_cost_usd
        ));
    }
    out.push('\n');
    out.push_str("top models\n");
    let mut models = report.by_model.clone();
    models.sort_by(|a, b| b.totals.total_tokens().cmp(&a.totals.total_tokens()));
    for b in models.iter().take(10) {
        out.push_str(&format!(
            "  {:<40} {:>10} tokens  ${:.4}\n",
            b.key,
            b.totals.total_tokens(),
            b.totals.estimated_cost_usd + b.totals.approx_cost_usd
        ));
    }
    out
}

/// The agents that were found on this machine.
pub fn available_agents(paths: &Paths) -> Vec<Agent> {
    Agent::ALL
        .into_iter()
        .filter(|agent| match agent {
            Agent::OpenCode => paths.opencode_db.exists(),
            Agent::Dsh => paths.dsh_sessions.exists(),
            Agent::Mcode => paths.mcode_db.exists(),
            Agent::Pi => paths.pi_sessions.exists(),
            Agent::Hermes => paths.hermes_db.exists(),
            Agent::ClaudeCode => paths.claude_projects.exists(),
            Agent::OpenClaude => paths.openclaude_projects.exists(),
            Agent::QClaw => paths.qclaw_agents.exists(),
            Agent::CodeWhale => paths.codewhale_sessions.exists(),
            Agent::QwenCode => paths.qwen_projects.exists(),
            Agent::Marvis => paths.marvis_db.exists(),
            Agent::Kun => paths.kun_db.exists(),
            Agent::RooCode => paths.roocode_tasks.exists(),
            Agent::Coworker => paths.coworker_db.exists(),
            Agent::Qoder => paths.qoder_db.exists(),
            Agent::Omp => paths.omp_sessions.exists(),
            Agent::Deveco => paths.deveco_db.exists(),
        })
        .collect()
}
