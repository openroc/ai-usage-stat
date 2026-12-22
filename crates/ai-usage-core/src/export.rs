//! The report as text and as files.

use crate::model::UsageRecord;
use crate::report::Report;

/// A human readable summary, used by the command line.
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
    if report.by_host.len() > 1 || report.by_host.iter().any(|b| b.key != "local") {
        out.push('\n');
        out.push_str("by host\n");
        for b in &report.by_host {
            out.push_str(&format!(
                "  {:<16} {:>10} tokens  {:>5} records  ${:.4}\n",
                b.key,
                b.totals.total_tokens(),
                b.totals.records,
                b.totals.estimated_cost_usd + b.totals.approx_cost_usd
            ));
        }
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

pub fn report_json(report: &Report) -> String {
    serde_json::to_string_pretty(report).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// The raw records, one per row.
pub fn records_csv(records: &[UsageRecord]) -> String {
    let mut out = String::new();
    out.push_str(
        "host,agent,session_id,ts,project,provider,model,agent_name,input,output,reasoning,cache_read,cache_write,total_tokens,reported_cost_usd\n",
    );
    for r in records {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
            csv_field(&r.host),
            csv_field(r.agent.as_str()),
            csv_field(&r.session_id),
            r.ts,
            csv_field(&r.project),
            csv_field(&r.provider),
            csv_field(&r.model),
            csv_field(&r.agent_name),
            r.input,
            r.output,
            r.reasoning,
            r.cache_read,
            r.cache_write,
            r.total_tokens(),
            r.cost_usd.map(|c| format!("{c:.6}")).unwrap_or_default(),
        ));
    }
    out
}

/// The aggregated report, one section per grouping.
pub fn report_csv(report: &Report) -> String {
    let mut out = String::new();
    let mut section = |title: &str, buckets: &[crate::report::Bucket]| {
        out.push_str(&format!("\n# {title}\n"));
        out.push_str("key,records,sessions,input,output,reasoning,cache_read,cache_write,total_tokens,reported_cost_usd,estimated_cost_usd,approx_cost_usd\n");
        for b in buckets {
            out.push_str(&format!(
                "{},{},{},{},{},{},{},{},{},{},{},{}\n",
                csv_field(&b.key),
                b.totals.records,
                b.totals.sessions,
                b.totals.input,
                b.totals.output,
                b.totals.reasoning,
                b.totals.cache_read,
                b.totals.cache_write,
                b.totals.total_tokens(),
                format!("{:.6}", b.totals.reported_cost_usd),
                format!("{:.6}", b.totals.estimated_cost_usd),
                format!("{:.6}", b.totals.approx_cost_usd),
            ));
        }
    };
    section("totals", std::slice::from_ref(&crate::report::Bucket {
        key: "all".to_string(),
        totals: report.totals.clone(),
    }));
    section("by_agent", &report.by_agent);
    section("by_model", &report.by_model);
    section("by_project", &report.by_project);
    section("by_day", &report.by_day);
    section("by_host", &report.by_host);

    out.push_str("\n# sessions\n");
    out.push_str("host,agent,session_id,ts,project,model,records,total_tokens,reported_cost_usd,estimated_cost_usd,approx_cost_usd\n");
    for s in &report.sessions {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{}\n",
            csv_field(&s.host),
            s.agent.as_str(),
            csv_field(&s.session_id),
            s.ts,
            csv_field(&s.project),
            csv_field(&s.model),
            s.totals.records,
            s.totals.total_tokens(),
            format!("{:.6}", s.totals.reported_cost_usd),
            format!("{:.6}", s.totals.estimated_cost_usd),
            format!("{:.6}", s.totals.approx_cost_usd),
        ));
    }
    out
}

fn csv_field(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}
