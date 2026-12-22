//! The command line front end: re-read the agents, then print and export the report.

use std::path::PathBuf;

use ai_usage_core::remote;
use ai_usage_core::{Agent, Filter, Paths, RemoteMachine, SyncReport};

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
    let mut home: Option<PathBuf> = None;
    let mut host = String::from("local");
    let mut hosts: Vec<String> = Vec::new();
    let mut remotes: Vec<String> = Vec::new();
    let mut all_remotes = false;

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
            "--home" => home = Some(PathBuf::from(args.next().ok_or("--home needs a path")?)),
            "--host" => host = args.next().ok_or("--host needs a name")?,
            "--hosts" => {
                let v = args.next().ok_or("--hosts needs names")?;
                hosts.extend(v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
            }
            "--remote" => {
                let name = args.next().ok_or("--remote needs a name")?;
                remotes.push(name);
            }
            "--remote-all" => all_remotes = true,
            "--no-scan" => no_scan = true,
            "--quiet" => quiet = true,
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    let mut paths = match &home {
        Some(h) => Paths::from_home(h.clone(), None, false),
        None => Paths::detect(),
    };
    if let Some(cache) = cache {
        paths.cache_db = cache;
    }

    // The rows of this machine carry the name 'local', so a mirrored home needs
    // a name of its own: the two would write over each other's rows.
    host = host_for(&home, &host)?;

    let machines = remote_machines(&paths, &remotes, all_remotes)?;

    let filter = Filter {
        // Without a choice of its own the report holds the agents the
        // configuration file says are read.
        agents: if agents.is_empty() {
            Some(paths.agents.enabled_agents())
        } else {
            Some(agents)
        },
        since: days.map(|d| {
            ai_usage_core::now_millis() - d * 24 * 60 * 60 * 1000
        }),
        until: None,
        hosts: (!hosts.is_empty()).then_some(hosts),
    };

    let (report, sync) = if no_scan {
        (ai_usage_core::report_from_cache(&paths, &filter)?, SyncReport::default())
    } else {
        let mut sync = SyncReport::default();
        // The remote machines are pulled first, so their rows are in the cache.
        for machine in &machines {
            match ai_usage_core::sync_remote(machine, &filter, &paths.agents) {
                Ok((pulled, _, scanned)) => {
                    if !quiet {
                        println!(
                            "pulled {:<16} {} · {} files · {} KB · {} ms",
                            machine.name,
                            pulled.method,
                            pulled.files,
                            pulled.bytes / 1024,
                            pulled.elapsed_ms
                        );
                    }
                    sync.merge(scanned);
                }
                Err(e) => return Err(format!("{}: {e}", machine.name)),
            }
        }
        let (report, scanned) = ai_usage_core::collect_and_report_host(&paths, &filter, &host)?;
        sync.merge(scanned);
        (report, sync)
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
        std::fs::write(&path, ai_usage_core::report_json(&report))
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    if let Some(path) = csv_out {
        std::fs::write(&path, ai_usage_core::report_csv(&report))
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    if let Some(path) = records_out {
        let records = ai_usage_core::cached_records(&paths, &filter)?;
        std::fs::write(&path, ai_usage_core::records_csv(&records))
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    Ok(())
}

/// The host name the scan may use.
///
/// The rows of this machine carry the name 'local', so a mirrored home needs a
/// name of its own: the two would write over each other's rows.
fn host_for(home: &Option<PathBuf>, host: &str) -> Result<String, String> {
    if home.is_some() && remote::is_reserved_name(host) {
        return Err(
            "--home needs a --host of its own: 'local' is the name of this machine's rows"
                .to_string(),
        );
    }
    Ok(host.to_string())
}

/// The remote machines to pull, from the machine list the program keeps.
fn remote_machines(
    paths: &Paths,
    wanted: &[String],
    all: bool,
) -> Result<Vec<RemoteMachine>, String> {
    if wanted.is_empty() && !all {
        return Ok(Vec::new());
    }
    let config = remote::RemoteConfig::load(&remote::config_path(&paths.data_dir))?;
    let mut out: Vec<RemoteMachine> = Vec::new();
    for name in wanted {
        let machine = config
            .machines
            .iter()
            .find(|m| &m.name == name)
            .ok_or_else(|| format!("unknown machine: {name}"))?;
        out.push(machine.clone());
    }
    if all {
        for machine in config.machines.iter().filter(|m| m.enabled) {
            if !out.iter().any(|m| m.name == machine.name) {
                out.push(machine.clone());
            }
        }
    }
    Ok(out)
}

const HELP: &str = "\
ai-usage-cli - local AI agent usage statistics

usage: ai-usage-cli [options]

  --agent <name>   only this agent (opencode, dsh, mcode, pi, hermes, claude, qwen,
                   openclaude, qclaw, codewhale, marvis, kun, roocode, coworker,
                   qoder, omp, deveco, easyclaw);
                   repeatable
  --days <n>       only the last n days
  --home <path>    scan a mirrored home directory instead of this machine's home
                   (needs a --host of its own)
  --host <name>    label scanned records with this host name (default: local)
  --hosts <a,b>    show only these hosts from the cache (repeatable / comma-separated)
  --remote <name>  pull this remote machine over ssh and count it (repeatable)
  --remote-all     pull every remote machine of the machine list
  --json <path>    write the report as JSON
  --csv <path>     write the report as CSV
  --records <path> write the raw records as CSV
  --cache <path>   use another cache database
  --no-scan        report the cache without re-reading the agents
  --quiet          print nothing but the export results
";

#[cfg(test)]
mod tests {
    use super::*;

    /// A mirrored home needs a name of its own, so the rows of this machine are
    /// not written over.
    #[test]
    fn a_mirrored_home_needs_a_host_of_its_own() {
        assert!(host_for(&Some(PathBuf::from("C:/mirror")), "local").is_err());
        assert!(host_for(&Some(PathBuf::from("C:/mirror")), "mac13").is_ok());
        // This machine's own home is read under the name 'local'.
        assert!(host_for(&None, "local").is_ok());
    }
}
