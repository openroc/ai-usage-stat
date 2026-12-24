//! The agent configuration: which agents are read, and where their files are.
//!
//! The file lives next to the cache, in `agents.json`, and is written with the
//! defaults the first time the program runs, so it can be edited by hand:
//!
//! ```json
//! {
//!   "agents": [
//!     { "id": "claude", "label": "Claude Code", "enabled": true,
//!       "paths": ["~/.claude/projects"] },
//!     { "id": "hermes", "label": "Hermes", "enabled": false, "paths": [] }
//!   ]
//! }
//! ```
//!
//! A path may be written as it is, or with `~` for the home folder, `%DATA%`
//! for the data folder of the machine and `%APPDATA%` for the roaming folder,
//! so the same entry finds the files on this machine and on a mirrored one.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::Agent;

/// One agent in the configuration file.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentEntry {
    /// The id of the agent the program knows, e.g. "claude".
    pub id: String,
    /// The name that is shown in the list.
    #[serde(default)]
    pub label: String,
    /// Whether the agent is read at all.
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    /// Where its files are.
    #[serde(default)]
    pub paths: Vec<String>,
}

fn enabled_by_default() -> bool {
    true
}

/// The agents the program reads.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentConfig {
    #[serde(default)]
    pub agents: Vec<AgentEntry>,
}

impl AgentConfig {
    /// The agents the program knows, with the place their files live by default.
    pub fn defaults() -> AgentConfig {
        AgentConfig {
            agents: Agent::ALL
                .into_iter()
                .map(|agent| AgentEntry {
                    id: agent.as_str().to_string(),
                    label: agent.label().to_string(),
                    enabled: true,
                    paths: default_paths(agent),
                })
                .collect(),
        }
    }

    /// The configuration file, next to the cache.
    pub fn config_path(data_dir: &Path) -> PathBuf {
        data_dir.join("ai-usage-stat").join("agents.json")
    }

    /// Read the configuration, or write the defaults when there is none yet.
    ///
    /// A file that cannot be read is an error and is left alone, so a mistake in
    /// it does not cost the settings.
    pub fn load_or_default(path: &Path) -> Result<AgentConfig, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let config = AgentConfig::defaults();
                // A file that cannot be written is no reason to stop.
                let _ = config.save(path);
                Ok(config)
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Write the configuration.
    ///
    /// The file is written beside the real one and then moved into place, so a
    /// crash halfway does not leave a half-written file that cannot be read.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| format!("{e}"))?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, format!("{text}\n")).map_err(|e| format!("{}: {e}", temp.display()))?;
        std::fs::rename(&temp, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The entry of an agent, when the file has one.
    pub fn entry(&self, id: &str) -> Option<&AgentEntry> {
        self.agents.iter().find(|entry| entry.id == id)
    }

    /// The entries that are read.
    pub fn enabled(&self) -> Vec<&AgentEntry> {
        self.agents.iter().filter(|entry| entry.enabled).collect()
    }

    /// The agents that are read, whether they have files or not.
    ///
    /// An agent that is read but has no files still belongs in the report: what
    /// it wrote before stays in the cache and is still worth showing.
    ///
    /// An agent the file does not mention is read with the places it has by
    /// default, so an agent that is added later works without the file being
    /// touched. An agent that is switched off is not read.
    pub fn enabled_agents(&self) -> Vec<Agent> {
        Agent::ALL
            .into_iter()
            .filter(|agent| match self.entry(agent.as_str()) {
                Some(entry) => entry.enabled,
                None => true,
            })
            .collect()
    }

    /// The agents that are read, with the paths of every entry that names them.
    ///
    /// A file may name the same agent twice. The paths of all the entries that
    /// name it are read, so nothing the user wrote is lost. The places the
    /// agent has by default are always read and the entry adds the other ones,
    /// so the same entry finds the files on this machine and on a mirrored one.
    /// An agent the file does not mention is read with the ones it has by
    /// default.
    pub fn enabled_paths(&self) -> Vec<(Agent, Vec<String>)> {
        let mut out: Vec<(Agent, Vec<String>)> = Vec::new();
        for entry in self.enabled() {
            let Some(agent) = Agent::parse(&entry.id) else {
                continue;
            };
            let mut paths = default_paths(agent);
            for path in &entry.paths {
                if !paths.contains(path) {
                    paths.push(path.clone());
                }
            }
            match out.iter_mut().find(|(known, _)| *known == agent) {
                Some((_, known)) => {
                    for path in paths {
                        if !known.contains(&path) {
                            known.push(path);
                        }
                    }
                }
                None => out.push((agent, paths)),
            }
        }
        for agent in Agent::ALL {
            if self.entry(agent.as_str()).is_none() {
                out.push((agent, default_paths(agent)));
            }
        }
        out
    }

    /// The name an agent is shown with.
    pub fn label_of(&self, agent: Agent) -> String {
        match self.entry(agent.as_str()) {
            Some(entry) if !entry.label.is_empty() => entry.label.clone(),
            _ => agent.label().to_string(),
        }
    }

    /// The ids in the file the program does not know, so the user can be told.
    pub fn unknown_ids(&self) -> Vec<String> {
        self.agents
            .iter()
            .filter(|entry| Agent::parse(&entry.id).is_none())
            .map(|entry| entry.id.clone())
            .collect()
    }
}

/// Where the files of an agent live by default.
///
/// The order matters for the agents that keep more than one kind of file: the
/// first path is the main one, the second the older one.
fn default_paths(agent: Agent) -> Vec<String> {
    let one = |path: &str| vec![path.to_string()];
    match agent {
        Agent::OpenCode => one("~/.local/share/opencode/opencode.db"),
        Agent::Dsh => one("~/.dsh/sessions"),
        Agent::Mcode => vec![
            "~/.minimax/v2/sqlite/runtime-state.sqlite".to_string(),
            "~/.minimax/sqlite.db".to_string(),
        ],
        Agent::Pi => one("~/.pi/agent/sessions"),
        Agent::Hermes => vec![
            "%DATA%/hermes/state.db".to_string(),
            "%DATA%/hermes/profiles".to_string(),
            // macOS keeps the data of the app in the application support folder,
            // so it is named as well.
            "~/Library/Application Support/hermes/state.db".to_string(),
            "~/Library/Application Support/hermes/profiles".to_string(),
            // The Hermes of macOS keeps its database in the folder of its own
            // home, which holds much more than the database.
            "~/.hermes/state.db".to_string(),
            "~/.hermes/profiles".to_string(),
        ],
        Agent::ClaudeCode => one("~/.claude/projects"),
        Agent::OpenClaude => one("~/.openclaude/projects"),
        Agent::QClaw => one("~/.qclaw/agents"),
        Agent::CodeWhale => one("~/.codewhale/sessions"),
        Agent::QwenCode => one("~/.qwen/projects"),
        Agent::Marvis => one("~/.marvis/database/data.db"),
        Agent::Kun => one("~/.kun/data/index.sqlite3"),
        Agent::RooCode => vec![
            "%APPDATA%/Code/User/globalStorage/rooveterinaryinc.roo-cline/tasks".to_string(),
            "%APPDATA%/Void/User/globalStorage/rooveterinaryinc.roo-cline/tasks".to_string(),
        ],
        Agent::Coworker => one("%APPDATA%/coworker/coworker.db"),
        Agent::Qoder => one("%APPDATA%/Qoder/SharedClientCache/cache/db/local.db"),
        Agent::Omp => one("~/.omp/agent/sessions"),
        Agent::Deveco => one("~/.local/share/deveco/deveco.db"),
        Agent::EasyClaw => one("~/.easyclaw/agents/main/sessions"),
        Agent::Freehand => one("~/.freehand/sessions"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file that is written the first time holds every agent the program
    /// knows, with a place for their files.
    #[test]
    fn the_defaults_hold_every_agent() {
        let config = AgentConfig::defaults();
        assert_eq!(config.agents.len(), Agent::ALL.len());
        for agent in Agent::ALL {
            let entry = config.entry(agent.as_str()).expect("entry");
            assert!(entry.enabled);
            assert_eq!(entry.label, agent.label());
            assert!(!entry.paths.is_empty(), "{} has no path", agent.as_str());
        }
    }

    /// The file that is written can be read back, and what is in it is kept.
    #[test]
    fn a_written_file_is_read_back() {
        let dir = std::env::temp_dir().join("ai-usage-agents-test");
        let path = AgentConfig::config_path(&dir);
        let _ = std::fs::remove_file(&path);

        let mut config = AgentConfig::load_or_default(&path).expect("defaults");
        assert!(path.exists(), "the file was not written");
        let entry = config
            .agents
            .iter_mut()
            .find(|entry| entry.id == "claude")
            .expect("claude");
        entry.enabled = false;
        entry.paths = vec!["D:/work/.claude/projects".to_string()];
        config.save(&path).expect("save");

        let read = AgentConfig::load_or_default(&path).expect("read");
        assert!(!read.entry("claude").unwrap().enabled);
        assert_eq!(
            read.entry("claude").unwrap().paths,
            vec!["D:/work/.claude/projects".to_string()]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that cannot be read is an error, and the settings are left alone.
    #[test]
    fn a_broken_file_is_an_error() {
        let dir = std::env::temp_dir().join("ai-usage-agents-broken");
        let path = AgentConfig::config_path(&dir);
        std::fs::create_dir_all(path.parent().unwrap()).expect("dir");
        std::fs::write(&path, "{ not json").expect("write");
        assert!(AgentConfig::load_or_default(&path).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{ not json",
            "the file was touched"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent that is switched off is not read, and one that is read is read
    /// even when it has no files today.
    #[test]
    fn a_switched_off_agent_is_not_read() {
        let mut config = AgentConfig::defaults();
        let entry = config
            .agents
            .iter_mut()
            .find(|entry| entry.id == "hermes")
            .expect("hermes");
        entry.enabled = false;

        assert!(!config.enabled_agents().contains(&Agent::Hermes));
        assert!(config.enabled_agents().contains(&Agent::ClaudeCode));
        assert!(!config.enabled_paths().iter().any(|(agent, _)| *agent == Agent::Hermes));
    }

    /// A file that names the same agent twice is one agent with both paths.
    #[test]
    fn the_same_agent_twice_is_one_agent() {
        let mut config = AgentConfig::defaults();
        let entry = config
            .agents
            .iter_mut()
            .find(|entry| entry.id == "claude")
            .expect("claude");
        entry.paths.push("D:/work/.claude/projects".to_string());
        config.agents.push(AgentEntry {
            id: "claude".to_string(),
            label: "Claude Code".to_string(),
            enabled: true,
            paths: vec!["E:/more/.claude/projects".to_string()],
        });

        let paths = config.enabled_paths();
        let claude = paths
            .iter()
            .find(|(agent, _)| *agent == Agent::ClaudeCode)
            .expect("claude");
        assert_eq!(paths.len(), Agent::ALL.len(), "the agent is listed twice");
        assert_eq!(claude.1.len(), 3);
        assert!(claude.1.contains(&"E:/more/.claude/projects".to_string()));
    }

    /// An entry without paths keeps the ones the agent has by default.
    #[test]
    fn an_entry_without_paths_keeps_the_default_ones() {
        let mut config = AgentConfig::defaults();
        for entry in config.agents.iter_mut() {
            entry.paths.clear();
        }
        let paths = config.enabled_paths();
        assert_eq!(paths.len(), Agent::ALL.len());
        for (agent, paths) in paths {
            assert!(!paths.is_empty(), "{} has no path", agent.as_str());
        }
    }

    /// An agent the file does not mention is read with the places it has by
    /// default, so an agent that is added later works without the file.
    #[test]
    fn an_agent_that_is_not_in_the_file_is_read_with_its_default_places() {
        let mut config = AgentConfig::defaults();
        config.agents.retain(|entry| entry.id != "freehand");

        assert!(config.enabled_agents().contains(&Agent::Freehand));
        let paths = config.enabled_paths();
        let freehand = paths
            .iter()
            .find(|(agent, _)| *agent == Agent::Freehand)
            .expect("freehand");
        assert_eq!(freehand.1, vec!["~/.freehand/sessions".to_string()]);
    }

    /// The places an agent has by default are read as well, so the same entry
    /// finds the files on this machine and on a mirrored one.
    #[test]
    fn an_entry_adds_to_the_default_places() {
        let mut config = AgentConfig::defaults();
        let entry = config
            .agents
            .iter_mut()
            .find(|entry| entry.id == "hermes")
            .expect("hermes");
        entry.paths = vec!["D:/work/hermes/state.db".to_string()];

        let paths = config.enabled_paths();
        let hermes = paths
            .iter()
            .find(|(agent, _)| *agent == Agent::Hermes)
            .expect("hermes");
        assert!(hermes.1.contains(&"D:/work/hermes/state.db".to_string()));
        assert!(hermes.1.contains(&"~/.hermes/state.db".to_string()));
    }
}
