//! Aggregation: the cached records turned into the numbers the UI and the exports show.

use std::collections::BTreeMap;

use chrono::{Local, TimeZone};
use serde::Serialize;

use crate::model::{Agent, UsageRecord};
use crate::pricing::{PriceBook, PriceMatch, TokenCounts};

#[derive(Clone, Debug, Default, Serialize)]
pub struct Totals {
    pub records: usize,
    pub sessions: usize,
    pub input: i64,
    pub output: i64,
    pub reasoning: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    /// The sum of the costs the agents themselves reported.
    pub reported_cost_usd: f64,
    /// The cost of the records the price book priced for the right provider.
    pub estimated_cost_usd: f64,
    /// The cost of the records the price book only knew by model name.
    pub approx_cost_usd: f64,
    /// How many records the price book priced for the right provider.
    pub priced_records: usize,
    /// How many records were priced by model name alone.
    pub model_only_records: usize,
    /// How many records belong to a subscription plan.
    pub included_records: usize,
    /// How many records no price book knows.
    pub unknown_records: usize,
}

impl Totals {
    pub fn total_tokens(&self) -> i64 {
        self.input + self.output + self.reasoning + self.cache_read + self.cache_write
    }

    /// The tokens that were actually produced.
    pub fn output_tokens(&self) -> i64 {
        self.output + self.reasoning
    }

    fn add(&mut self, other: &Totals) {
        self.records += other.records;
        self.input += other.input;
        self.output += other.output;
        self.reasoning += other.reasoning;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.reported_cost_usd += other.reported_cost_usd;
        self.estimated_cost_usd += other.estimated_cost_usd;
        self.approx_cost_usd += other.approx_cost_usd;
        self.priced_records += other.priced_records;
        self.model_only_records += other.model_only_records;
        self.included_records += other.included_records;
        self.unknown_records += other.unknown_records;
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Bucket {
    pub key: String,
    pub totals: Totals,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionRow {
    pub session_id: String,
    pub agent: Agent,
    pub project: String,
    pub model: String,
    pub ts: i64,
    pub totals: Totals,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub totals: Totals,
    pub by_agent: Vec<Bucket>,
    pub by_model: Vec<Bucket>,
    pub by_project: Vec<Bucket>,
    pub by_day: Vec<Bucket>,
    pub sessions: Vec<SessionRow>,
}

/// Builds the report. `book` may be empty, in which case only reported costs are known.
pub fn build(records: &[UsageRecord], book: &PriceBook) -> Report {
    let mut report = Report::default();
    let mut agents: BTreeMap<String, Group> = BTreeMap::new();
    let mut models: BTreeMap<String, Group> = BTreeMap::new();
    let mut projects: BTreeMap<String, Group> = BTreeMap::new();
    let mut days: BTreeMap<String, Group> = BTreeMap::new();
    let mut sessions: BTreeMap<(String, String), SessionRow> = BTreeMap::new();
    let mut session_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

    for record in records {
        let (price, match_kind) = book.lookup(&record.provider, &record.model);
        let cost = book.cost(
            price,
            &TokenCounts {
                input: record.input,
                output: record.output,
                cache_read: record.cache_read,
                cache_write: record.cache_write,
            },
        );
        // A record priced by model name alone is a guess, so it is kept apart from the
        // cost we can stand behind.
        let (estimated, approx) = match match_kind {
            PriceMatch::Unknown | PriceMatch::Included => (0.0, 0.0),
            PriceMatch::ModelOnly => (0.0, cost),
            _ => (cost, 0.0),
        };

        let totals = Totals {
            records: 1,
            sessions: 0,
            input: record.input,
            output: record.output,
            reasoning: record.reasoning,
            cache_read: record.cache_read,
            cache_write: record.cache_write,
            reported_cost_usd: record.cost_usd.unwrap_or(0.0),
            estimated_cost_usd: estimated,
            approx_cost_usd: approx,
            priced_records: usize::from(
                match_kind == PriceMatch::Exact || match_kind == PriceMatch::Canonical,
            ),
            model_only_records: usize::from(match_kind == PriceMatch::ModelOnly),
            included_records: usize::from(match_kind == PriceMatch::Included),
            unknown_records: usize::from(match_kind == PriceMatch::Unknown),
        };

        report.totals.add(&totals);

        agents
            .entry(record.agent.as_str().to_string())
            .or_default()
            .add(&totals, &record.session_id);
        models
            .entry(model_key(&record.provider, &record.model))
            .or_default()
            .add(&totals, &record.session_id);
        projects
            .entry(project_key(&record.project))
            .or_default()
            .add(&totals, &record.session_id);
        days
            .entry(day_key(record.ts))
            .or_default()
            .add(&totals, &record.session_id);

        let key = (record.agent.as_str().to_string(), record.session_id.clone());
        let row = sessions.entry(key).or_insert_with(|| SessionRow {
            session_id: record.session_id.clone(),
            agent: record.agent,
            project: record.project.clone(),
            model: record.model.clone(),
            ts: record.ts,
            totals: Totals::default(),
        });
        row.totals.add(&totals);
        if record.ts < row.ts {
            row.ts = record.ts;
        }
        if session_ids.insert(record.session_id.clone()) {
            report.totals.sessions += 1;
        }
    }

    report.by_agent = into_buckets(agents);
    report.by_model = into_buckets(models);
    report.by_project = into_buckets(projects);
    report.by_day = into_buckets(days);
    report.sessions = sessions.into_values().collect();
    report.sessions.sort_by(|a, b| b.ts.cmp(&a.ts));
    report
}

fn into_buckets(map: BTreeMap<String, Group>) -> Vec<Bucket> {
    map.into_iter()
        .map(|(key, group)| Bucket {
            key,
            totals: group.totals,
        })
        .collect()
}

/// A bucket's totals plus the sessions that ran into it.
#[derive(Default)]
struct Group {
    totals: Totals,
    session_ids: std::collections::HashSet<String>,
}

impl Group {
    fn add(&mut self, totals: &Totals, session_id: &str) {
        self.totals.add(totals);
        if self.session_ids.insert(session_id.to_string()) {
            self.totals.sessions += 1;
        }
    }
}

fn model_key(provider: &str, model: &str) -> String {
    if provider.is_empty() {
        model.to_string()
    } else {
        format!("{provider}/{model}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(session: &str, model: &str, provider: &str, input: i64, output: i64) -> UsageRecord {
        UsageRecord {
            key: format!("{session}/{model}"),
            agent: Agent::OpenCode,
            session_id: session.to_string(),
            project: "C:/work".to_string(),
            model: model.to_string(),
            provider: provider.to_string(),
            agent_name: "build".to_string(),
            ts: 1_700_000_000_000,
            input,
            output,
            reasoning: 0,
            cache_read: 0,
            cache_write: 0,
            cost_usd: None,
            source_unit: "unit".to_string(),
        }
    }

    #[test]
    fn totals_add_up() {
        let book = PriceBook::default();
        let records = vec![
            record("s1", "m1", "p", 100, 10),
            record("s1", "m2", "p", 200, 20),
            record("s2", "m1", "p", 300, 30),
        ];
        let report = build(&records, &book);

        assert_eq!(report.totals.records, 3);
        assert_eq!(report.totals.sessions, 2);
        assert_eq!(report.totals.input, 600);
        assert_eq!(report.totals.output, 60);
        assert_eq!(report.totals.total_tokens(), 660);
        assert_eq!(report.sessions.len(), 2);
    }

    #[test]
    fn a_bucket_counts_each_session_once() {
        let book = PriceBook::default();
        let records = vec![
            record("s1", "m1", "p", 100, 10),
            record("s1", "m2", "p", 200, 20),
        ];
        let report = build(&records, &book);

        let agent = &report.by_agent[0];
        assert_eq!(agent.key, "opencode");
        assert_eq!(agent.totals.records, 2);
        assert_eq!(agent.totals.sessions, 1);
    }

    #[test]
    fn the_cost_split_covers_every_record() {
        let book = PriceBook::default();
        let records = vec![record("s1", "m1", "p", 100, 10)];
        let report = build(&records, &book);
        let t = &report.totals;

        assert_eq!(
            t.priced_records + t.model_only_records + t.included_records + t.unknown_records,
            t.records
        );
    }
}

fn project_key(project: &str) -> String {
    if project.is_empty() {
        "(unknown)".to_string()
    } else {
        project.to_string()
    }
}

/// The local calendar day of a timestamp, as `YYYY-MM-DD`.
pub fn day_key(ts_millis: i64) -> String {
    match Local.timestamp_millis_opt(ts_millis).single() {
        Some(dt) => dt.format("%Y-%m-%d").to_string(),
        None => "????-??-??".to_string(),
    }
}
