//! The command line front end: re-read the agents, then print and export the report.

use std::path::PathBuf;

use ai_usage_core::model::Agent;
use ai_usage_core::paths::Paths;
use ai_usage_core::store::Filter;

fn main() {
    if let Err(e) = run() {
        eprintln!("ai-usage-cli: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut agents: Vec<Agent> = Vec::new();
    let mut days: Option<i64> = None;
    let mut json_out: Option<PathBuf> = None;
    let mut csv_out: Option<PathBuf> = None;
    let mut records_out: Option<PathBuf> = None;
    let mut no_scan = false;
    let mut quiet = false;
    let mut cache: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--agent" => {
                let name = args.next().ok_or("--agent needs a name")?;
                let agent = Agent::parse(&name).ok_or(format!("unknown agent: {name}"))?;
                agents.push(agent);
            }
            "--days" => {
                let value = args.next().ok_or("--days needs a number")?;
                days = Some(value.parse().map_err(|_| format!("bad --days: {value}"))?);
            }
            "--json" => json_out = Some(PathBuf::from(args.next().ok_or("--json needs a path")?)),
            "--csv" => csv_out = Some(PathBuf::from(args.next().ok_or("--csv needs a path")?)),
            "--records" => {
                records_out = Some(PathBuf::from(args.next().ok_or("--records needs a path")?))
            }
            "--cache" => cache = Some(PathBuf::from(args.next().ok_or("--cache needs a path")?)),
            "--no-scan" => no_scan = true,
            "--quiet" => quiet = true,
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    let mut paths = Paths::detect();
    if let Some(cache) = cache {
        paths.cache_db = cache;
    }

    let filter = Filter {
        agents: (!agents.is_empty()).then_some(agents),
        since: days.map(|d| {
            ai_usage_core::store::now_millis() - d * 24 * 60 * 60 * 1000
        }),
        until: None,
    };

    let (report, sync) = if no_scan {
        (ai_usage_core::report_from_cache(&paths, &filter)?, Default::default())
    } else {
        ai_usage_core::collect_and_report(&paths, &filter)?
    };

    if !quiet {
        print!("{}", ai_usage_core::summary(&report));
        for entry in &sync.per_agent {
            if entry.units_scanned > 0 {
                println!(
                    "scanned {:<16} {} units, {} rows",
                    entry.agent.as_str(),
                    entry.units_scanned,
                    entry.rows
                );
            }
            for error in &entry.errors {
                println!("warning {:<11} {error}", entry.agent.as_str());
            }
        }
    }

    if let Some(path) = json_out {
        std::fs::write(&path, ai_usage_core::export::report_json(&report))
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    if let Some(path) = csv_out {
        std::fs::write(&path, ai_usage_core::export::report_csv(&report))
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    if let Some(path) = records_out {
        let store = ai_usage_core::store::Store::open(&paths.cache_db)?;
        let records = store.records(&filter)?;
        std::fs::write(&path, ai_usage_core::export::records_csv(&records))
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    Ok(())
}

const HELP: &str = "\
ai-usage-cli - local AI agent usage statistics

usage: ai-usage-cli [options]

  --agent <name>   only this agent (opencode, dsh, mcode, pi, hermes, claude, qwen,
                   openclaude, qclaw, codewhale, marvis, kun, roocode, coworker,
                   qoder, omp, deveco);
                   repeatable
  --days <n>       only the last n days
  --json <path>    write the report as JSON
  --csv <path>     write the report as CSV
  --records <path> write the raw records as CSV
  --cache <path>   use another cache database
  --no-scan        report the cache without re-reading the agents
  --quiet          print nothing but the export results
";
