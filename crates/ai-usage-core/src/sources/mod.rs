//! One module per agent. Each collector lists the units of work it owns (files or
//! databases) and turns one unit into normalised records.

pub mod claude;
pub mod codewhale;
pub mod coworker;
pub mod deveco;
pub mod dsh;
pub mod easyclaw;
pub mod freehand;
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

use std::path::{Path, PathBuf};

use crate::model::Agent;
use crate::paths::Paths;
use crate::source::{Collector, SourceUnit};

/// The collectors of the agents that are read, with the paths the configuration
/// file gives them.
///
/// An agent may have more than one path. Most agents read every path the same
/// way, so each one gets a collector of its own; the few that keep more than one
/// kind of file take their first and their second path.
pub fn all(paths: &Paths) -> Vec<Box<dyn Collector>> {
    let mut collectors: Vec<Box<dyn Collector>> = Vec::new();
    for (agent, templates) in paths.agents.enabled_paths() {
        let mut resolved: Vec<PathBuf> = Vec::new();
        for template in templates {
            let path = paths.roots.resolve(&template);
            // Two templates can name one place, e.g. the data folder of macOS
            // and the application support folder. It is read once.
            if !resolved.contains(&path) {
                resolved.push(path);
            }
        }
        if resolved.is_empty() {
            continue;
        }
        match agent {
            Agent::OpenCode => {
                for path in resolved {
                    collectors.push(Box::new(opencode::OpenCode::new(path)));
                }
            }
            Agent::Dsh => {
                for path in resolved {
                    collectors.push(Box::new(dsh::Dsh::new(path)));
                }
            }
            Agent::Mcode => {
                collectors.push(Box::new(mcode::Mcode::new(resolved)));
            }
            Agent::Pi => {
                for path in resolved {
                    collectors.push(Box::new(pi::Pi::new(path)));
                }
            }
            Agent::Hermes => {
                collectors.push(Box::new(hermes::Hermes::new(resolved)));
            }
            Agent::ClaudeCode => {
                for path in resolved {
                    collectors.push(Box::new(claude::ClaudeLike::new(
                        Agent::ClaudeCode,
                        path,
                        "claude",
                    )));
                }
            }
            Agent::OpenClaude => {
                for path in resolved {
                    collectors.push(Box::new(claude::ClaudeLike::new(
                        Agent::OpenClaude,
                        path,
                        "openclaude",
                    )));
                }
            }
            Agent::QwenCode => {
                for path in resolved {
                    collectors.push(Box::new(qwen::QwenCode::new(path)));
                }
            }
            Agent::QClaw => {
                for path in resolved {
                    collectors.push(Box::new(qclaw::QClaw::new(path)));
                }
            }
            Agent::CodeWhale => {
                for path in resolved {
                    collectors.push(Box::new(codewhale::CodeWhale::new(path)));
                }
            }
            Agent::Marvis => {
                for path in resolved {
                    collectors.push(Box::new(marvis::Marvis::new(path)));
                }
            }
            Agent::Kun => {
                for path in resolved {
                    collectors.push(Box::new(kun::Kun::new(path)));
                }
            }
            Agent::RooCode => {
                collectors.push(Box::new(roocode::RooCode::new(resolved)));
            }
            Agent::Coworker => {
                for path in resolved {
                    collectors.push(Box::new(coworker::Coworker::new(path)));
                }
            }
            Agent::Qoder => {
                for path in resolved {
                    collectors.push(Box::new(qoder::Qoder::new(path)));
                }
            }
            Agent::Omp => {
                for path in resolved {
                    collectors.push(Box::new(omp::Omp::new(path)));
                }
            }
            Agent::Deveco => {
                for path in resolved {
                    collectors.push(Box::new(deveco::Deveco::new(path)));
                }
            }
            Agent::EasyClaw => {
                for path in resolved {
                    collectors.push(Box::new(easyclaw::EasyClaw::new(path)));
                }
            }
            Agent::Freehand => {
                for path in resolved {
                    collectors.push(Box::new(freehand::Freehand::new(path)));
                }
            }
        }
    }
    collectors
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
