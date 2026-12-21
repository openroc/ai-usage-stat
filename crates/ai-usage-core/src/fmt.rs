//! Number formatting shared by the CLI and the dashboard.

/// A token count as a short string: `1.2M`, `345k`, `812`.
pub fn fmt_tokens(tokens: i64) -> String {
    let negative = tokens < 0;
    let value = tokens.unsigned_abs() as f64;
    let body = if value >= 1_000_000_000.0 {
        format!("{:.2}B", value / 1_000_000_000.0)
    } else if value >= 1_000_000.0 {
        format!("{:.2}M", value / 1_000_000.0)
    } else if value >= 10_000.0 {
        format!("{:.1}k", value / 1_000.0)
    } else {
        format!("{value}")
    };
    if negative { format!("-{body}") } else { body }
}

/// A cost in dollars: `$0.00` up to `$12.34`.
pub fn fmt_cost(cost: f64) -> String {
    if cost == 0.0 {
        "$0.00".to_string()
    } else if cost < 0.01 {
        format!("${cost:.4}")
    } else {
        format!("${cost:.2}")
    }
}
