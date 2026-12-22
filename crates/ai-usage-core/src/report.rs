//! Aggregation: the cached records turned into the numbers the UI and the exports show.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{Datelike, Local, TimeZone};
use serde::Serialize;

use crate::model::{Agent, UsageRecord};
use crate::pricing::{Price, PriceBook, PriceMatch, TokenCounts};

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
    pub host: String,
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
    pub by_host: Vec<Bucket>,
    pub sessions: Vec<SessionRow>,
}

/// Builds the report. `book` may be empty, in which case only reported costs are known.
pub fn build(records: &[UsageRecord], book: &PriceBook) -> Report {
    let mut report = Report::default();
    // The same session, model, project and day come back for every record, so each
    // of them is given a number once and looked up by reference after that. Building
    // a string per record is what made this slow on a big cache.
    let mut agents = Interner::new();
    let mut projects = Interner::new();
    let mut hosts = Interner::new();
    let mut agent_groups: BTreeMap<u32, Group> = BTreeMap::new();
    let mut project_groups: BTreeMap<u32, Group> = BTreeMap::new();
    let mut host_groups: BTreeMap<u32, Group> = BTreeMap::new();
    let mut model_groups: BTreeMap<u32, Group> = BTreeMap::new();
    let mut day_groups: BTreeMap<i32, Group> = BTreeMap::new();
    // The sessions of a machine, and the rows of the table: a session id is only
    // unique per machine, and one session can hold rows of two agents.
    let mut session_numbers: HashMap<String, HashMap<String, u32>> = HashMap::new();
    let mut session_count = 0u32;
    let mut row_numbers: HashMap<u32, HashMap<u32, u32>> = HashMap::new();
    let mut rows: Vec<SessionRow> = Vec::new();
    // The models and their prices, looked up once per model instead of per record.
    let mut models: HashMap<String, HashMap<String, Model>> = HashMap::new();
    let mut model_keys: Vec<String> = Vec::new();
    let mut days = Days::new();

    for record in records {
        let agent_number = agents.number(record.agent.as_str());
        let host_number = hosts.number(&record.host);
        let project_number = projects.number(project_key(&record.project));
        let model = match models
            .get(record.provider.as_str())
            .and_then(|m| m.get(record.model.as_str()))
        {
            Some(found) => *found,
            None => {
                let found = Model {
                    number: model_keys.len() as u32,
                    price: book.lookup(&record.provider, &record.model),
                };
                model_keys.push(model_key(&record.provider, &record.model));
                models
                    .entry(record.provider.clone())
                    .or_default()
                    .insert(record.model.clone(), found);
                found
            }
        };
        let (price, match_kind) = model.price;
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

        // A session id only means something on the machine that produced it, so the
        // buckets count sessions per host, the same way the totals do.
        let session_number = match session_numbers
            .get(record.host.as_str())
            .and_then(|m| m.get(record.session_id.as_str()))
        {
            Some(number) => *number,
            None => {
                let number = session_count;
                session_count += 1;
                session_numbers
                    .entry(record.host.clone())
                    .or_default()
                    .insert(record.session_id.clone(), number);
                report.totals.sessions += 1;
                number
            }
        };

        agent_groups
            .entry(agent_number)
            .or_default()
            .add(&totals, session_number);
        model_groups
            .entry(model.number)
            .or_default()
            .add(&totals, session_number);
        project_groups
            .entry(project_number)
            .or_default()
            .add(&totals, session_number);
        day_groups
            .entry(days.number(record.ts))
            .or_default()
            .add(&totals, session_number);
        host_groups
            .entry(host_number)
            .or_default()
            .add(&totals, session_number);

        let row_number = match row_numbers
            .get(&session_number)
            .and_then(|m| m.get(&agent_number))
        {
            Some(number) => *number,
            None => {
                let number = rows.len() as u32;
                rows.push(SessionRow {
                    session_id: record.session_id.clone(),
                    host: record.host.clone(),
                    agent: record.agent,
                    project: record.project.clone(),
                    model: record.model.clone(),
                    ts: record.ts,
                    totals: Totals::default(),
                });
                row_numbers
                    .entry(session_number)
                    .or_default()
                    .insert(agent_number, number);
                number
            }
        };
        let row = &mut rows[row_number as usize];
        row.totals.add(&totals);
        if record.ts < row.ts {
            row.ts = record.ts;
        }
    }

    report.by_agent = into_buckets(agent_groups, &agents);
    report.by_project = into_buckets(project_groups, &projects);
    report.by_host = into_buckets(host_groups, &hosts);
    report.by_model = model_keys
        .iter()
        .enumerate()
        .map(|(number, key)| Bucket {
            key: key.clone(),
            totals: model_groups
                .get(&(number as u32))
                .map(|g| g.totals.clone())
                .unwrap_or_default(),
        })
        .collect();
    report.by_model.sort_by(|a, b| a.key.cmp(&b.key));
    report.by_day = day_groups
        .into_iter()
        .map(|(day, group)| Bucket {
            key: day_name(day),
            totals: group.totals,
        })
        .collect();
    report.sessions = rows;
    report.sessions.sort_by(|a, b| b.ts.cmp(&a.ts));
    report
}

/// A model and what its price is.
#[derive(Clone, Copy)]
struct Model {
    number: u32,
    price: (Price, PriceMatch),
}

/// Hands out a number for every distinct string, so a value that repeats for every
/// record is only built once.
#[derive(Default)]
struct Interner {
    numbers: HashMap<String, u32>,
    values: Vec<String>,
}

impl Interner {
    fn new() -> Interner {
        Interner::default()
    }

    fn number(&mut self, value: &str) -> u32 {
        if let Some(number) = self.numbers.get(value) {
            return *number;
        }
        let number = self.values.len() as u32;
        self.values.push(value.to_string());
        self.numbers.insert(value.to_string(), number);
        number
    }

    fn value(&self, number: u32) -> &str {
        &self.values[number as usize]
    }
}

fn into_buckets(groups: BTreeMap<u32, Group>, names: &Interner) -> Vec<Bucket> {
    let mut buckets: Vec<Bucket> = groups
        .into_iter()
        .map(|(number, group)| Bucket {
            key: names.value(number).to_string(),
            totals: group.totals,
        })
        .collect();
    buckets.sort_by(|a, b| a.key.cmp(&b.key));
    buckets
}

/// A bucket's totals plus the sessions that ran into it.
#[derive(Default)]
struct Group {
    totals: Totals,
    sessions: HashSet<u32>,
}

impl Group {
    fn add(&mut self, totals: &Totals, session: u32) {
        self.totals.add(totals);
        if self.sessions.insert(session) {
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
            host: "local".to_string(),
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

    #[test]
    fn the_same_session_id_on_two_machines_counts_twice() {
        let book = PriceBook::default();
        let mut remote = record("s1", "m1", "p", 100, 10);
        remote.host = "mac13".to_string();
        remote.key = "mac13::s1/m1".to_string();
        let records = vec![record("s1", "m1", "p", 100, 10), remote];
        let report = build(&records, &book);

        assert_eq!(report.totals.records, 2);
        assert_eq!(report.totals.sessions, 2);
        assert_eq!(report.sessions.len(), 2);
        // The buckets count the session per machine, so they agree with the totals.
        assert_eq!(report.by_agent[0].totals.sessions, 2);
        assert_eq!(report.by_model[0].totals.sessions, 2);
        assert_eq!(report.by_project[0].totals.sessions, 2);
        assert_eq!(report.by_day[0].totals.sessions, 2);
        assert_eq!(report.by_host.len(), 2);
    }

    /// The buckets carry the name of the day, the model and the project.
    #[test]
    fn the_buckets_are_named() {
        let book = PriceBook::default();
        let mut later = record("s1", "m1", "p", 100, 10);
        later.ts = 1_700_000_000_000 + 86_400_000;
        let mut nameless = record("s2", "m2", "", 10, 1);
        nameless.project = String::new();
        let records = vec![record("s1", "m1", "p", 100, 10), later, nameless];

        let report = build(&records, &book);

        assert_eq!(report.by_day.len(), 2);
        assert_eq!(report.by_day[0].key, day_key(1_700_000_000_000));
        assert_eq!(report.by_day[1].key, day_key(1_700_000_000_000 + 86_400_000));
        assert_eq!(report.by_model[0].key, "m2");
        assert_eq!(report.by_model[1].key, "p/m1");
        assert_eq!(report.by_project[0].key, "(unknown)");
        assert_eq!(report.by_project[1].key, "C:/work");
    }
}

fn project_key(project: &str) -> &str {
    if project.is_empty() {
        "(unknown)"
    } else {
        project
    }
}

/// The local calendar day of a timestamp, as a number of days.
///
/// The day of a record is asked for on every record, and a timezone lookup is not
/// cheap, so the day that was asked for last is kept: the records of a day all
/// fall in it, and the lookup is a comparison.
struct Days {
    start: i64,
    end: i64,
    number: i32,
}

impl Days {
    fn new() -> Days {
        Days {
            start: 0,
            end: 0,
            number: i32::MIN,
        }
    }

    fn number(&mut self, ts: i64) -> i32 {
        if ts >= self.start && ts < self.end {
            return self.number;
        }
        let Some(dt) = Local.timestamp_millis_opt(ts).single() else {
            return i32::MIN;
        };
        let date = dt.date_naive();
        let number = date.num_days_from_ce();
        let start = date
            .and_hms_opt(0, 0, 0)
            .and_then(|d| d.and_local_timezone(Local).single())
            .map(|d| d.timestamp_millis())
            .unwrap_or(ts);
        let end = date
            .succ_opt()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .and_then(|d| d.and_local_timezone(Local).single())
            .map(|d| d.timestamp_millis())
            .unwrap_or(start + 86_400_000);
        self.start = start;
        self.end = end;
        self.number = number;
        number
    }
}

/// The name of a day number, as `YYYY-MM-DD`.
fn day_name(day: i32) -> String {
    if day == i32::MIN {
        return "????-??-??".to_string();
    }
    match chrono::NaiveDate::from_num_days_from_ce_opt(day) {
        Some(date) => date.format("%Y-%m-%d").to_string(),
        None => "????-??-??".to_string(),
    }
}

/// The local calendar day of a timestamp, as `YYYY-MM-DD`.
pub fn day_key(ts_millis: i64) -> String {
    match Local.timestamp_millis_opt(ts_millis).single() {
        Some(dt) => dt.format("%Y-%m-%d").to_string(),
        None => "????-??-??".to_string(),
    }
}
