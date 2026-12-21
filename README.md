# ai-usage-stat

Local statistics for the AI coding agents that run on this machine: **OpenCode**,
**DeepSeek Harness (dsh)**, **minimax Code (mcode)**, **Pi**, **Hermes**,
**Claude Code**, **OpenClaude**, **Qwen Code**, **QClaw**, **CodeWhale**,
**Marvis**, **Kun**, **Roo Code**, **Coworker**, **Qoder**, **OMP** and **deveco**.

The agents keep their own usage logs in their own formats. This project reads those
logs, normalises them into one record shape, caches them in a local SQLite database,
and reports them two ways: a **Rune GUI dashboard** and a **CLI** that can print or
export the same numbers.

Nothing leaves the machine. No network calls, no telemetry.

## Layout

| Crate | What it is |
| --- | --- |
| `crates/ai-usage-core` | The collectors, the SQLite cache, the price book, the report and the exports. Also holds the `ai-usage-cli` binary. Never links Rune. |
| `crates/ai-usage-stat` | The Rune GUI dashboard (`ai-usage-stat`). |

Rune is pinned to `anomalyco/rune` at `96fcdb7d448d062abaf2825534aedecfb01f1db0`.

## Building

```sh
cargo build --release          # both crates
cargo test -p ai-usage-core    # unit tests for pricing and aggregation
```

`.cargo/config.toml` sets `git-fetch-with-cli = true`; libgit2 cannot fetch the Rune
repository over this network.

## The CLI

```sh
ai-usage-cli                      # scan the agents and print a summary
ai-usage-cli --agent dsh --agent pi
ai-usage-cli --days 7
ai-usage-cli --no-scan            # report the cache without re-reading the agents
ai-usage-cli --quiet --json out.json --csv out.csv --records records.csv
```

The summary lists records, sessions, models, the token split and the cost split,
then a breakdown per agent, model, project and day.

### Cost: three different numbers

Most of these agents run on a subscription, so they report `cost = 0` for every
turn. A price book turns that into a number, but not always a number worth
trusting, so the report keeps them apart:

* **reported** — the cost the agent itself reported. Usually 0 for plan users.
* **estimated** — priced from the provider's own entry in the price book.
* **approx** — the model was recognised but the provider was not (for example
  `custom_provider:oneapi/...`), so the model's canonical price was used instead.

Claude Code, OpenClaude, Qwen Code and Marvis do not record which provider served
the request, so their records land in **approx**.

Records that no price book knows, and records that belong to a plan with an
all-zero price, are counted separately rather than priced at zero. The four counts
(`priced`, `model-only`, `in-plan`, `unpriced`) always add up to the record count.

## The GUI

```sh
cargo run --release -p ai-usage-stat
```

The window shows a header with the scan status and the export buttons, a sidebar
with the agent toggles and the time window (all / 7d / 30d), four KPI cards, a
daily token chart, a top-model chart, and a sortable table of sessions.

On startup it loads the cache so the first frame already has numbers, then
re-scans in the background and updates when the scan lands.

A release build is a windowed app: no console window pops up behind it. Debug
builds keep the console, where Rune's diagnostics are worth reading.

> **Headless snapshots need a debug build.** `ai-usage-stat --snap out.png` and
> `--tree out.txt` hang in a release build — this reproduces with a two-line Rune
> app, so it is a bug in Rune's release-mode headless capture, not in this project.
> Use `cargo run -p ai-usage-stat -- --snap out.png` (debug) for headless captures.

## Counting a turn

One assistant turn is one API request, but the agents do not all write it the same
way. Claude Code and OpenClaude write **one line per content block**, and every one
of those lines repeats the same usage — the input and the cache numbers belong to
the request, and only the last block knows how many tokens came out. Summing the
lines would count the same request several times, so the collector folds the blocks
of a message into one record and keeps the last line.

OpenClaude writes a compacted copy of some sessions next to the original. The copies
carry the same session id, so the record key is the same and they are counted once.

Two of the agents do not report enough to be priced well:

* **QClaw** routes the models itself, so the model is always `modelroute` and no
  price book knows it. The tokens are exact, the price is not.
* **CodeWhale** only writes a token total per session, without a split and without
  per-turn usage. The total is counted as **input**, so the token count is exact
  while the price of those tokens is an estimate.

**Qoder** picks the model itself too and only writes the routing name (`auto`,
`efficient`), so its records can at best be priced by that name.

A few of them write the tokens in a way that has to be taken apart again:

* **Marvis** and **Kun** count the cached tokens as part of the input, so the cache
  read is taken out of the input. Marvis also counts the thinking tokens as part of
  the output, so they are taken out of it.
* **Qoder** counts the cached tokens as part of the prompt as well, so the same is
  done there.
* **Kun** writes its cost in yuan, so the cost is left out and the tokens are priced
  from the price book instead.
* **Roo Code** writes the usage of a request as a JSON string inside the message
  line. The extension does not record which model served the request, only which
  API profile it used, so the model stays unknown and the records are not priced.
* **Hermes** writes one row per session and model, with a row for the chat itself
  and a row for each side job such as a title or a compression. Every profile
  under `hermes/profiles/` keeps its own database, and those sessions are its own.
* **OMP** writes the side jobs of a session, such as the title of the session,
  as separate entries next to the messages. Those are real requests, so they are
  counted as well.

## What is not collected

WorkBuddy stores the size of the context window rather than the tokens it used,
and the remaining agents on this machine (Codex CLI, Gemini CLI, Cline, Copilot
CLI, Lingma, Trae) have no usage data in their logs at all. They are left
out rather than guessed at. The cron log of QClaw is left out for the same
reason: it holds the size of the context of a scheduled run, not the tokens
the run used.

## Sources

| Agent | Where its logs live |
| --- | --- |
| OpenCode | `~/.local/share/opencode/opencode.db` |
| DeepSeek Harness | `~/.dsh/sessions/<project>/<session>/session.v*.jsonl.zstd` |
| minimax Code | `~/.minimax/v2/sqlite/runtime-state.sqlite` and `~/.minimax/sqlite.db` |
| Pi | `~/.pi/agent/sessions/<project>/<ts>_<uuid>.jsonl` |
| Hermes | `%LOCALAPPDATA%\hermes/state.db` and `%LOCALAPPDATA%\hermes\profiles\<profile>\state.db` |
| Claude Code | `~/.claude/projects/<project>/<session>.jsonl` |
| OpenClaude | `~/.openclaude/projects/<project>/<session>.jsonl` |
| Qwen Code | `~/.qwen/projects/<project>/chats/<session>.jsonl` |
| QClaw | `~/.qclaw/agents/<agent>/sessions/<session>.jsonl` |
| CodeWhale | `~/.codewhale/sessions/<session>.json` |
| Marvis | `~/.marvis/database/data.db` |
| Kun | `~/.kun/data/index.sqlite3` |
| Roo Code | `%APPDATA%\Code\User\globalStorage\rooveterinaryinc.roo-cline\tasks\<task>\ui_messages.json` |
| Coworker | `%APPDATA%\coworker\coworker.db` |
| Qoder | `%APPDATA%\Qoder\SharedClientCache\cache\db\local.db` |
| OMP | `~/.omp/agent/sessions/<project>/<ts>_<uuid>.jsonl` |
| deveco | `~/.local/share/deveco/deveco.db` |

The price books live at `~/.dsh/storages/dsh-context/price-book.v1.json` and
`%LOCALAPPDATA%\hermes/models_dev_cache.json`.

### Adding another agent

The sources are compiled in, so there is no "add source" dialog: a new agent is a
collector, not a setting. To add one:

1. Add a variant to `Agent` in `crates/ai-usage-core/src/model.rs`, with its
   `as_str` (the name in the cache and the CLI) and its `label` (the name in the UI).
2. Write `crates/ai-usage-core/src/sources/<name>.rs`: a `Collector` that lists the
   agent's files as `SourceUnit`s and turns one file into `UsageRecord`s. The pi
   collector is the shortest example.
3. Point at the agent's directory in `Paths` (`paths.rs`), and register the collector
   in `sources::all`.
4. Add it to `agent_of` in `paths.rs` and to `available_agents` in `lib.rs`.

The window and the CLI need no change: the sidebar toggles are built from
`Agent::ALL`, and `--agent <name>` reads the same list. Bump `SCHEMA_VERSION` in
`store.rs` when a collector starts reading a file differently, so the cached rows
are dropped instead of mixed with rows that mean something else.

The dsh sessions are zstd-compressed and use multi-frame streams, so they are
decoded with `zstd` (libzstd) rather than a pure-Rust decoder, which rejects
their block sizes.

## The cache

The cache lives at `%LOCALAPPDATA%\ai-usage-stat\cache.db`. Each source file is
tracked by path, size and modification time, so a scan only re-reads what changed.
Deleting the file forces a full re-scan.
