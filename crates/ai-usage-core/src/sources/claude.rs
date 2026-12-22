//! Claude Code: `~/.claude/projects/<encoded-cwd>/<session-id>.jsonl`.
//!
//! Plain JSONL, one line per event. The assistant lines carry the model's usage:
//! `input_tokens` counts only the tokens that were not read from the cache, so the
//! cache read and the cache creation are separate again here. `output_tokens`
//! includes the thinking tokens, which are split out so nothing is counted twice.
//!
//! Claude Code does not record which provider served the request, so the provider
//! stays empty and the price book can only match these records by model name.
//!
//! The OpenClaude fork writes the same transcripts under `~/.openclaude/projects`,
//! so both are read by the same collector.

use std::path::PathBuf;

use serde_json::Value;

use crate::model::{Agent, UsageRecord};
use crate::source::SourceUnit;
use crate::source::Collector;
use crate::sources::{collect_jsonl_files, parse_iso_millis};

/// Reads the transcripts of a Claude Code style agent.
pub struct ClaudeLike {
    agent: Agent,
    root: PathBuf,
    /// The prefix of the record key, so two agents never share a key.
    prefix: &'static str,
}

impl ClaudeLike {
    pub fn new(agent: Agent, root: PathBuf, prefix: &'static str) -> ClaudeLike {
        ClaudeLike {
            agent,
            root,
            prefix,
        }
    }
}

impl Collector for ClaudeLike {
    fn agent(&self) -> Agent {
        self.agent
    }

    fn units(&self) -> Result<Vec<SourceUnit>, String> {
        let mut units = Vec::new();
        collect_jsonl_files(&self.root, &mut units);
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }

    fn read(&self, unit: &SourceUnit) -> Result<Vec<UsageRecord>, String> {
        let text = std::fs::read_to_string(&unit.id).map_err(|e| format!("claude: {e}"))?;
        Ok(parse(&text, &unit.id, self.agent, self.prefix))
    }
}

/// Parses one session file into records.
fn parse(text: &str, unit_id: &str, agent: Agent, prefix: &str) -> Vec<UsageRecord> {
    // The file name is the session id when a line does not carry one.
    let file_session = unit_id
        .rsplit(['/', '\\'])
        .next()
        .and_then(|name| name.strip_suffix(".jsonl"))
        .unwrap_or_default()
        .to_string();
    // One assistant message is written as several lines, one per content block, and every
    // one of them repeats the same usage. So the blocks are folded into one record per
    // message, otherwise the same tokens are counted several times.
    let mut by_message: std::collections::HashMap<String, UsageRecord> =
        std::collections::HashMap::new();

    for line in text.lines() {
        if line.len() < 2 {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["type"].as_str() != Some("assistant") {
            continue;
        }
        let message = &v["message"];
        let usage = &message["usage"];

        let input = usage["input_tokens"].as_i64().unwrap_or(0);
        let cache_read = usage["cache_read_input_tokens"].as_i64().unwrap_or(0);
        let cache_write = usage["cache_creation_input_tokens"].as_i64().unwrap_or(0);
        let output_total = usage["output_tokens"].as_i64().unwrap_or(0);
        let thinking = usage["output_tokens_details"]["thinking_tokens"]
            .as_i64()
            .unwrap_or(0);
        if input + cache_read + cache_write + output_total == 0 {
            continue;
        }
        // The thinking tokens are part of the output, so they are taken out of it.
        let output = (output_total - thinking).max(0);

        let session_id = v["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&file_session)
            .to_string();
        let project = v["cwd"].as_str().unwrap_or_default().to_string();
        let model = message["model"]
            .as_str()
            .filter(|m| !m.is_empty())
            .or_else(|| v["requestedModel"].as_str())
            .unwrap_or_default()
            .to_string();
        let ts = parse_iso_millis(v["timestamp"].as_str().unwrap_or("")).unwrap_or(0);
        let uuid = v["uuid"].as_str().unwrap_or_default();
        let message_id = message["id"].as_str().filter(|s| !s.is_empty()).unwrap_or(uuid);

        let record = UsageRecord {
            key: format!("{prefix}:{session_id}:{message_id}"),
            agent,
            session_id,
            project,
            model,
            provider: String::new(),
            agent_name: String::new(),
            ts,
            input,
            output,
            reasoning: thinking,
            cache_read,
            cache_write,
            cost_usd: None,
            host: "local".to_string(),
            source_unit: unit_id.to_string(),
        };
        // The blocks of one message repeat the same usage, and the last one carries the
        // final output, so the last line of the message is the one that is kept.
        by_message.insert(message_id.to_string(), record);
    }

    let mut records: Vec<UsageRecord> = by_message.into_values().collect();
    records.sort_by(|a, b| a.ts.cmp(&b.ts));
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assistant_line_becomes_one_record() {
        let line = r#"{"type":"assistant","uuid":"u1","sessionId":"s1","cwd":"H:\\work",
            "timestamp":"2026-12-16T07:12:53.000Z",
            "message":{"model":"claude-sonnet-4-5","usage":{"input_tokens":100,
            "cache_creation_input_tokens":20,"cache_read_input_tokens":300,
            "output_tokens":50,"output_tokens_details":{"thinking_tokens":30}}}}"#;
        let records = parse(line.replace('\n', "").as_str(), "unit", Agent::ClaudeCode, "claude");

        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r.agent, Agent::ClaudeCode);
        assert_eq!(r.session_id, "s1");
        assert_eq!(r.project, "H:\\work");
        assert_eq!(r.model, "claude-sonnet-4-5");
        assert_eq!(r.input, 100);
        assert_eq!(r.cache_read, 300);
        assert_eq!(r.cache_write, 20);
        // The thinking tokens are part of the output, so they must not be counted twice.
        assert_eq!(r.output, 20);
        assert_eq!(r.reasoning, 30);
        assert_eq!(r.total_tokens(), 470);
    }

    #[test]
    fn other_lines_are_ignored() {
        let line = r#"{"type":"user","message":{"role":"user"}}"#;
        assert!(parse(line, "unit", Agent::ClaudeCode, "claude").is_empty());
    }

    #[test]
    fn the_blocks_of_one_message_count_once() {
        // Claude Code writes one line per content block, each repeating the usage.
        let usage = r#""usage":{"input_tokens":100,"cache_creation_input_tokens":0,"cache_read_input_tokens":300,"output_tokens":50,"output_tokens_details":{"thinking_tokens":30}}"#;
        let text = (0..3)
            .map(|block| {
                format!(
                    r#"{{"type":"assistant","uuid":"u{block}","sessionId":"s1","apiBlockIndex":{block},"message":{{"id":"m1","model":"m",{usage}}}}}"#
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let records = parse(&text, "unit", Agent::ClaudeCode, "claude");

        assert_eq!(records.len(), 1);
        assert_eq!(records[0].total_tokens(), 450);
    }

    #[test]
    fn the_openclaude_fork_keeps_its_own_keys() {
        // The fork writes the same lines, so only the agent and the key prefix differ.
        let line = r#"{"type":"assistant","uuid":"u1","sessionId":"s1","cwd":"H:\\work",
            "timestamp":"2026-12-16T07:12:53.000Z",
            "message":{"id":"m1","model":"m","usage":{"input_tokens":10}}}"#;
        let records = parse(line.replace('\n', "").as_str(), "unit", Agent::OpenClaude, "openclaude");

        assert_eq!(records.len(), 1);
        assert_eq!(records[0].agent, Agent::OpenClaude);
        assert_eq!(records[0].key, "openclaude:s1:m1");
    }

    #[test]
    fn the_last_block_of_a_message_carries_the_output() {
        // The fork writes one line per content block: the blocks repeat the input and
        // only the last one knows how many tokens came out.
        let text = [0, 0, 193]
            .iter()
            .enumerate()
            .map(|(block, out)| {
                let line = r#"{"type":"assistant","uuid":"uBLOCK","sessionId":"s1","message":{"id":"m1","model":"m","usage":{"input_tokens":139,"cache_read_input_tokens":0,"cache_creation_input_tokens":14881,"output_tokens":OUT}}}"#;
                line.replace("uBLOCK", &format!("u{block}"))
                    .replace("OUT", &out.to_string())
            })
            .collect::<Vec<_>>()
            .join("\n");
        let records = parse(&text, "unit", Agent::OpenClaude, "openclaude");

        assert_eq!(records.len(), 1);
        assert_eq!(records[0].input, 139);
        assert_eq!(records[0].cache_write, 14881);
        assert_eq!(records[0].output, 193);
    }
}
