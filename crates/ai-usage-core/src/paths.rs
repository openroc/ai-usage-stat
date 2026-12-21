//! Where each agent keeps its data, and where our own cache lives.

use std::path::{Path, PathBuf};

use crate::model::Agent;

#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
    pub data_dir: PathBuf,
    pub opencode_db: PathBuf,
    pub dsh_sessions: PathBuf,
    pub dsh_price_book: PathBuf,
    pub mcode_db: PathBuf,
    pub mcode_older_db: PathBuf,
    pub pi_sessions: PathBuf,
    pub hermes_db: PathBuf,
    pub hermes_profiles: PathBuf,
    pub hermes_price_book: PathBuf,
    pub claude_projects: PathBuf,
    pub openclaude_projects: PathBuf,
    pub qclaw_agents: PathBuf,
    pub codewhale_sessions: PathBuf,
    pub qwen_projects: PathBuf,
    pub marvis_db: PathBuf,
    pub kun_db: PathBuf,
    pub roocode_tasks: PathBuf,
    pub coworker_db: PathBuf,
    pub qoder_db: PathBuf,
    pub omp_sessions: PathBuf,
    pub deveco_db: PathBuf,
    pub cache_db: PathBuf,
}

impl Paths {
    pub fn detect() -> Paths {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let data_dir = dirs::data_local_dir()
            .or_else(dirs::data_dir)
            .unwrap_or_else(|| home.join(".local").join("share"));
        let local = dirs::data_local_dir().unwrap_or_else(|| data_dir.clone());
        // The roaming folder holds what the VS Code extensions write.
        let roaming = dirs::config_dir().unwrap_or_else(|| data_dir.clone());
        Paths {
            opencode_db: home.join(".local/share/opencode/opencode.db"),
            dsh_sessions: home.join(".dsh/sessions"),
            dsh_price_book: home.join(".dsh/storages/dsh-context/price-book.v1.json"),
            mcode_db: home.join(".minimax/v2/sqlite/runtime-state.sqlite"),
            mcode_older_db: home.join(".minimax/sqlite.db"),
            pi_sessions: home.join(".pi/agent/sessions"),
            hermes_db: local.join("hermes/state.db"),
            hermes_profiles: local.join("hermes/profiles"),
            hermes_price_book: local.join("hermes/models_dev_cache.json"),
            claude_projects: home.join(".claude/projects"),
            openclaude_projects: home.join(".openclaude/projects"),
            qclaw_agents: home.join(".qclaw/agents"),
            codewhale_sessions: home.join(".codewhale/sessions"),
            qwen_projects: home.join(".qwen/projects"),
            marvis_db: home.join(".marvis/database/data.db"),
            kun_db: home.join(".kun/data/index.sqlite3"),
            roocode_tasks: roaming.join("Code/User/globalStorage/rooveterinaryinc.roo-cline/tasks"),
            coworker_db: roaming.join("coworker/coworker.db"),
            qoder_db: roaming.join("Qoder/SharedClientCache/cache/db/local.db"),
            omp_sessions: home.join(".omp/agent/sessions"),
            deveco_db: home.join(".local/share/deveco/deveco.db"),
            cache_db: data_dir.join("ai-usage-stat/cache.db"),
            home,
            data_dir,
        }
    }

    /// The price books that ship with the agents we read, cheapest to load first.
    pub fn price_books(&self) -> Vec<PathBuf> {
        let mut books = Vec::new();
        for p in [&self.hermes_price_book, &self.dsh_price_book] {
            if p.exists() {
                books.push(p.clone());
            }
        }
        books
    }
}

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

/// Which agent a unit belongs to, used to group units in the cache.
pub fn agent_of(unit_id: &str) -> Agent {
    if unit_id.contains("opencode.db") {
        Agent::OpenCode
    } else if unit_id.contains("runtime-state.sqlite") || unit_id.contains(".minimax/sqlite.db") {
        Agent::Mcode
    } else if unit_id.contains("hermes") {
        Agent::Hermes
    } else if unit_id.contains(".dsh") {
        Agent::Dsh
    } else if unit_id.contains(".openclaude") {
        Agent::OpenClaude
    } else if unit_id.contains(".qclaw") {
        Agent::QClaw
    } else if unit_id.contains(".codewhale") {
        Agent::CodeWhale
    } else if unit_id.contains(".marvis") {
        Agent::Marvis
    } else if unit_id.contains(".kun") {
        Agent::Kun
    } else if unit_id.contains("roo-cline") {
        Agent::RooCode
    } else if unit_id.contains("coworker") {
        Agent::Coworker
    } else if unit_id.contains("Qoder") {
        Agent::Qoder
    } else if unit_id.contains(".omp") {
        Agent::Omp
    } else if unit_id.contains("deveco") {
        Agent::Deveco
    } else if unit_id.contains(".claude") {
        Agent::ClaudeCode
    } else if unit_id.contains(".qwen") {
        Agent::QwenCode
    } else {
        Agent::Pi
    }
}
