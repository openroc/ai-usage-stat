//! JSON and CSV export.

use crate::model::UsageRecord;
use crate::report::Report;

pub fn report_json(report: &Report) -> String {
    serde_json::to_string_pretty(report).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// The raw records, one per row.
pub fn records_csv(records: &[UsageRecord]) -> String {
    let mut out = String::new();
    out.push_str(
        "agent,session_id,ts,project,provider,model,agent_name,input,output,reasoning,cache_read,cache_write,total_tokens,reported_cost_usd\n",
    );
    for r in records {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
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

    out.push_str("\n# sessions\n");
    out.push_str("agent,session_id,ts,project,model,records,total_tokens,reported_cost_usd,estimated_cost_usd,approx_cost_usd\n");
    for s in &report.sessions {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{}\n",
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
