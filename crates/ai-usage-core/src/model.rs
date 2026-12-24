//! The unified record every collector produces.

use serde::{Deserialize, Serialize};

/// The local agent a record came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    OpenCode,
    Dsh,
    Mcode,
    Pi,
    Hermes,
    #[serde(rename = "claude")]
    ClaudeCode,
    #[serde(rename = "qwen")]
    QwenCode,
    #[serde(rename = "openclaude")]
    OpenClaude,
    #[serde(rename = "qclaw")]
    QClaw,
    #[serde(rename = "codewhale")]
    CodeWhale,
    #[serde(rename = "marvis")]
    Marvis,
    #[serde(rename = "kun")]
    Kun,
    #[serde(rename = "roocode")]
    RooCode,
    #[serde(rename = "coworker")]
    Coworker,
    Qoder,
    Omp,
    Deveco,
    EasyClaw,
    Freehand,
}

impl Agent {
    pub const ALL: [Agent; 19] = [
        Agent::OpenCode,
        Agent::Dsh,
        Agent::Mcode,
        Agent::Pi,
        Agent::Hermes,
        Agent::ClaudeCode,
        Agent::QwenCode,
        Agent::OpenClaude,
        Agent::QClaw,
        Agent::CodeWhale,
        Agent::Marvis,
        Agent::Kun,
        Agent::RooCode,
        Agent::Coworker,
        Agent::Qoder,
        Agent::Omp,
        Agent::Deveco,
        Agent::EasyClaw,
        Agent::Freehand,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Agent::OpenCode => "opencode",
            Agent::Dsh => "dsh",
            Agent::Mcode => "mcode",
            Agent::Pi => "pi",
            Agent::Hermes => "hermes",
            Agent::ClaudeCode => "claude",
            Agent::QwenCode => "qwen",
            Agent::OpenClaude => "openclaude",
            Agent::QClaw => "qclaw",
            Agent::CodeWhale => "codewhale",
            Agent::Marvis => "marvis",
            Agent::Kun => "kun",
            Agent::RooCode => "roocode",
            Agent::Coworker => "coworker",
            Agent::Qoder => "qoder",
            Agent::Omp => "omp",
            Agent::Deveco => "deveco",
            Agent::EasyClaw => "easyclaw",
            Agent::Freehand => "freehand",
        }
    }

    /// The name shown in the UI.
    pub fn label(self) -> &'static str {
        match self {
            Agent::OpenCode => "OpenCode",
            Agent::Dsh => "DeepSeek Harness",
            Agent::Mcode => "minimax Code",
            Agent::Pi => "Pi",
            Agent::Hermes => "Hermes",
            Agent::ClaudeCode => "Claude Code",
            Agent::QwenCode => "Qwen Code",
            Agent::OpenClaude => "OpenClaude",
            Agent::QClaw => "QClaw",
            Agent::CodeWhale => "CodeWhale",
            Agent::Marvis => "Marvis",
            Agent::Kun => "Kun",
            Agent::RooCode => "Roo Code",
            Agent::Coworker => "Coworker",
            Agent::Qoder => "Qoder",
            Agent::Omp => "OMP",
            Agent::Deveco => "deveco",
            Agent::EasyClaw => "EasyClaw",
            Agent::Freehand => "Freehand",
        }
    }

    pub fn parse(s: &str) -> Option<Agent> {
        Agent::ALL.into_iter().find(|a| a.as_str() == s)
    }
}

/// One assistant turn's usage, normalised across every agent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UsageRecord {
    /// Stable identity of the record, unique across the whole cache.
    pub key: String,
    pub agent: Agent,
    pub session_id: String,
    /// The working directory / project the session ran in.
    pub project: String,
    pub model: String,
    pub provider: String,
    /// The agent's own name for the turn (`build`, `explore`, `pi-agent`, ...).
    pub agent_name: String,
    /// Epoch milliseconds.
    pub ts: i64,
    pub input: i64,
    pub output: i64,
    pub reasoning: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    /// The cost the source itself reported, when it reported one.
    pub cost_usd: Option<f64>,
    /// The unit of work this record was read from (a file path, a database path).
    pub source_unit: String,
    /// Which machine this record came from ("local", "mac13", ...).
    #[serde(default = "default_host")]
    pub host: String,
}

fn default_host() -> String {
    "local".to_string()
}

impl UsageRecord {
    /// Input plus output plus reasoning: the tokens actually produced.
    pub fn billable_output_tokens(&self) -> i64 {
        self.output + self.reasoning
    }

    pub fn total_tokens(&self) -> i64 {
        self.input + self.output + self.reasoning + self.cache_read + self.cache_write
    }
}
