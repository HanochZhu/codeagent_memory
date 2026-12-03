use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;

use anyhow::{bail, Result};
use cam::code::{
    clamp_debounce_ms, find, graph_counts, grep, index_project, index_project_with_progress, ls,
    read, refresh_project, refresh_project_with_progress, refs, sync_project, watch_project,
    Ambiguous, IncrementalLock, ReadOutcome, RefDir, RefOutcome, SymbolHints, DEFAULT_DEBOUNCE_MS,
};

use cam::memory::{
    add_solution_with_links, format_tree, show_solution, solution_tree, RecallOptions,
};
use cam::ops::{load_embedder, resolve_project};
use cam::output::{emit_error_json, emit_json, emit_text};
use cam::project::Project;
use cam::Config;
use clap::error::ErrorKind;
use clap::{Parser, Subcommand};
use serde::Serialize;

mod cli_progress;

#[derive(Parser)]
#[command(
    name = "cam",
    version,
    about = "CodeAgent memory: code graph + memory (CLI + MCP)"
)]
struct Cli {
    /// Project root (otherwise CAM_PROJECT, then .cam / .git walk-up, else cwd)
    #[arg(long, global = true, value_name = "DIR")]
    project: Option<PathBuf>,
    /// Print compact JSON instead of text
    #[arg(long, global = true)]
    json: bool,
    /// Pretty-print JSON (implies --json)
    #[arg(long, global = true)]
    pretty: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Update the graph. Incremental unless --force is given.
    Index {
        /// Rebuild every file even when the graph already exists
        #[arg(long)]
        force: bool,
    },
    /// Incrementally update the graph for files that changed
    Sync,
    /// Watch the project and update the graph when files change
    Watch {
        /// Quiet window in ms after the last relevant event (default 2000)
        #[arg(long, default_value_t = DEFAULT_DEBOUNCE_MS)]
        debounce_ms: u64,
    },
    /// List the indexed graph as a virtual filesystem
    Ls { virt_path: Option<String> },
    /// Read a file outline, a symbol body, or a node id from an ambiguous answer
    Read {
        virt_path: String,
        #[arg(long)]
        full: bool,
    },
    /// One-hop callers (in) or callees (out)
    Ref {
        /// Symbol name, virtual path (src/lib.rs/add), or node id
        symbol: String,
        /// Direction: in = callers, out = callees
        #[arg(long, value_enum)]
        dir: Option<RefDir>,
        /// Shorthand for --dir in
        #[arg(long, conflicts_with_all = ["dir", "callees"])]
        callers: bool,
        /// Shorthand for --dir out
        #[arg(long, conflicts_with_all = ["dir", "callers"])]
        callees: bool,
        /// Disambiguate: case-insensitive substring of the defining file path
        #[arg(long, value_name = "SUBSTR")]
        file: Option<String>,
        /// Disambiguate: node kind (function, method, struct, class, trait, enum, ...)
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// Scope to a sub-directory (a nested repo shown as `project` by `cam ls`)
        #[arg(long, value_name = "DIR")]
        scope: Option<String>,
    },
    /// Find symbols whose name contains a substring (case-insensitive)
    Find {
        /// Part of a symbol name, e.g. `recall` or `parse_ref`
        query: String,
        /// Keep only this node kind (function, method, struct, class, trait, enum, ...)
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// Keep only symbols whose file path contains this (case-insensitive)
        #[arg(long, value_name = "SUBSTR")]
        file: Option<String>,
        /// Keep only symbols under this sub-directory
        #[arg(long, value_name = "DIR")]
        scope: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Search literal text in indexed source files
    Grep {
        /// Literal text to search for
        query: String,
        /// Restrict to this project-relative directory
        #[arg(long, value_name = "DIR")]
        scope: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Hybrid recall: vector + BM25 fused with RRF
    Recall {
        query: String,
        #[arg(long, default_value_t = 3)]
        limit: usize,
        /// Rank the raw fused list only; skip pulling in the newest revision of each match
        #[arg(long)]
        no_expand: bool,
        /// Include older revisions that have been superseded
        #[arg(long)]
        include_superseded: bool,
        /// Clip long bodies below the top hit to snippets (read the rest with `mem show`)
        #[arg(long)]
        snippets: bool,
        /// Skip model2vec and use the test hash embedder
        #[arg(long, hide = true)]
        hash_embed: bool,
    },
    /// Add one memory: one fact, user habit or preference, recurring workflow, or problem solution path (body from --body, --file, or stdin)
    Add {
        /// One-line English title of this memory
        #[arg(long)]
        summary: String,
        /// Structural parent in the memory tree
        #[arg(long)]
        parent: Option<String>,
        /// Older revision replaced by this complete current memory
        #[arg(long)]
        supersedes: Option<String>,
        /// Related memory IDs to link in the knowledge graph
        #[arg(
            long = "link",
            visible_alias = "links",
            value_name = "ID",
            value_delimiter = ','
        )]
        links: Vec<String>,
        /// Read the body from a file
        #[arg(long, conflicts_with = "body")]
        file: Option<PathBuf>,
        /// Detail this one memory needs (supports non-Latin characters)
        #[arg(long, conflicts_with = "file")]
        body: Option<String>,
        #[arg(long, hide = true)]
        hash_embed: bool,
    },
    /// Browse the memory tree
    Mem {
        #[command(subcommand)]
        cmd: MemCmd,
    },
    /// Show the resolved project, database, and config
    Status,
    /// Read or update the global config
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// Start an MCP stdio server for the main coding agent
    Mcp,
}

#[derive(Subcommand)]
enum MemCmd {
    Tree,
    Show { id: String },
}

#[derive(Subcommand)]
enum ConfigCmd {
    Get,
    Set { key: String, value: String },
}

fn main() {
    let raw: Vec<String> = std::env::args().collect();
    let wants_json = raw.iter().any(|a| a == "--json" || a == "--pretty");
    let wants_pretty = raw.iter().any(|a| a == "--pretty");

    let cli = match Cli::try_parse_from(&raw) {
        Ok(cli) => cli,
        Err(err) => {
            let help = matches!(
                err.kind(),
                ErrorKind::DisplayHelp
                    | ErrorKind::DisplayVersion
                    | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            );
            if wants_json && !help {
                let message = err
                    .to_string()
                    .lines()
                    .next()
                    .unwrap_or("invalid arguments")
                    .trim_start_matches("error: ")
                    .to_string();
                let _ = emit_error_json("usage", &message, wants_pretty);
                std::process::exit(2);
            }
            let _ = err.print();
            std::process::exit(err.exit_code());
        }
    };

    let json = cli.json || cli.pretty;
    let pretty = cli.pretty;
    if let Err(err) = run(cli, json, pretty) {
        if json {
            let code = classify_error(&err);
            let _ = emit_error_json(code, &format!("{err:#}"), pretty);
        } else {
            eprintln!("error: {err:#}");
        }
        std::process::exit(1);
    }
}

fn classify_error(err: &anyhow::Error) -> &'static str {
    if err
        .chain()
        .any(|cause| cause.downcast_ref::<std::io::Error>().is_some())
    {
        return "io";
    }
    let message = err.to_string();
    if message.contains("not indexed") {
        "not_indexed"
    } else if message.contains("ambiguous") {
        "ambiguous"
    } else if message.contains("not found") || message.contains("no project found") {
        "not_found"
    } else if message.contains("required")
        || message.contains("specify")
        || message.contains("must be")
        || message.contains("does not")
        || message.contains("unsupported")
    {
        "usage"
    } else if message.contains("config") {
        "config"
    } else {
        "error"
    }
}

fn run(cli: Cli, json: bool, pretty: bool) -> Result<()> {
    let project_arg = cli.project.as_deref();
    match cli.command {
        Command::Mcp => {
            cam::mcp::serve_stdio(project_arg)?;
        }
        Command::Index { force } => {
            let project = resolve_project(project_arg)?;
            let _lock = acquire_incremental_writer(&project)?;
            let show_progress = !json && io::stderr().is_terminal();
            let mut progress = show_progress.then(cli_progress::ShimmerProgress::start);
            let bar = progress.as_mut();
            let report = match (force, bar) {
                (true, Some(bar)) => {
                    index_project_with_progress(&project, &mut |event| bar.on_progress(event))?
                }
                (false, Some(bar)) => {
                    refresh_project_with_progress(&project, &mut |event| bar.on_progress(event))?
                }
                (true, None) => index_project(&project)?,
                (false, None) => refresh_project(&project)?,
            };
            if let Some(bar) = progress.take() {
                bar.finish();
            }
            if json {
                emit_json(&report, pretty)?;
            } else {
                emit_text(format!(
                    "indexed {} files, {} nodes, {} edges ({} skipped)",
                    report.files, report.nodes, report.edges, report.skipped
                ));
            }
            if show_progress {
                cli_progress::outro();
            }
        }
        Command::Sync => {
            let project = resolve_project(project_arg)?;
            let _lock = acquire_incremental_writer(&project)?;
            let report = sync_project(&project)?;
            if json {
                emit_json(&report, pretty)?;
            } else {
                emit_text(format_sync(&report));
            }
        }
        Command::Watch { debounce_ms } => {
            let project = resolve_project(project_arg)?;
            let debounce_ms = clamp_debounce_ms(debounce_ms);
            if !json {
                emit_text(format!(
                    "watching {} (debounce {debounce_ms}ms)",
                    project.root.display()
                ));
            }
            let mut first = true;
            watch_project(
                &project,
                std::time::Duration::from_millis(debounce_ms),
                None,
                |report| {
                    let changed = report.files_added + report.files_modified + report.files_removed;
                    if !first && changed == 0 {
                        return;
                    }
                    first = false;
                    if json {
                        let _ = emit_json(report, pretty);
                    } else {
                        emit_text(format_sync(report));
                    }
                },
            )?;
        }
        Command::Ls { virt_path } => {
            let project = resolve_project(project_arg)?;
            let entries = ls(&project, virt_path.as_deref())?;
            if json {
                emit_json(&entries, pretty)?;
            } else {
                for e in entries {
                    let extra = match (e.start_line, e.end_line) {
                        (Some(s), Some(t)) => format!("  {s}-{t}"),
                        _ => String::new(),
                    };
                    println!("{:<8} {}{}", e.kind, e.path.unwrap_or(e.name), extra);
                }
            }
        }
        Command::Read { virt_path, full } => {
            let project = resolve_project(project_arg)?;
            let outcome = read(&project, &virt_path, full)?;
            if json {
                emit_json(&outcome, pretty)?;
            } else {
                match outcome {
                    ReadOutcome::Ok(result) => {
                        if result.kind != "outline" {
                            if let (Some(s), Some(t)) = (result.start_line, result.end_line) {
                                eprintln!("{}  {}-{}", result.path, s, t);
                            }
                        }
                        emit_text(result.source);
                    }
                    ReadOutcome::Ambiguous(ambiguous) => print_ambiguous(&ambiguous),
                }
            }
        }
        Command::Ref {
            symbol,
            dir,
            callers,
            callees,
            file,
            kind,
            scope,
        } => {
            let dir = resolve_ref_dir(dir, callers, callees)?;
            let project = resolve_project(project_arg)?;
            let hints = SymbolHints {
                file: file.as_deref(),
                kind: kind.as_deref(),
                scope: scope.as_deref(),
            };
            let outcome = refs(&project, &symbol, dir, hints)?;
            if json {
                emit_json(&outcome, pretty)?;
            } else {
                match outcome {
                    RefOutcome::Ok(result) => {
                        eprintln!(
                            "{}  {}:{}",
                            result.resolved.id,
                            result.resolved.file_path,
                            result.resolved.start_line
                        );
                        if result.refs.is_empty() {
                            emit_text("no refs");
                        } else {
                            for r in result.refs {
                                println!("{}  {}:{}", r.name, r.file_path, r.start_line);
                            }
                        }
                    }
                    RefOutcome::Ambiguous(ambiguous) => print_ambiguous(&ambiguous),
                }
            }
        }
        Command::Find {
            query,
            kind,
            file,
            scope,
            limit,
        } => {
            let project = resolve_project(project_arg)?;
            let hints = SymbolHints {
                file: file.as_deref(),
                kind: kind.as_deref(),
                scope: scope.as_deref(),
            };
            let result = find(&project, &query, hints, limit)?;
            if json {
                emit_json(&result, pretty)?;
            } else if result.hits.is_empty() {
                emit_text("no symbols");
            } else {
                for h in &result.hits {
                    println!("{:<10} {}  {}-{}", h.kind, h.path, h.start_line, h.end_line);
                }
                if result.total_matches > result.hits.len() {
                    eprintln!(
                        "(showing {} of {})",
                        result.hits.len(),
                        result.total_matches
                    );
                }
            }
        }
        Command::Grep {
            query,
            scope,
            limit,
        } => {
            let project = resolve_project(project_arg)?;
            let result = grep(&project, &query, scope.as_deref(), limit)?;
            if json {
                emit_json(&result, pretty)?;
            } else if result.hits.is_empty() {
                emit_text("no matches");
            } else {
                for hit in &result.hits {
                    println!("{}:{}  {}", hit.file_path, hit.line, hit.context);
                    if let Some(path) = &hit.symbol_path {
                        println!("  symbol: {path}");
                    }
                }
                if result.total_matches > result.hits.len() {
                    eprintln!(
                        "(showing {} of {})",
                        result.hits.len(),
                        result.total_matches
                    );
                }
            }
        }
        Command::Recall {
            query,
            limit,
            no_expand,
            include_superseded,
            snippets,
            hash_embed,
        } => {
            let project = resolve_project(project_arg)?;
            let embedder = load_embedder(hash_embed)?;
            let opts = RecallOptions {
                limit,
                expand: !no_expand,
                include_superseded,
                snippets,
            };
            let hits = cam::memory::recall(&project, embedder.as_ref(), &query, opts)?;
            if json {
                emit_json(&hits, pretty)?;
            } else if hits.is_empty() {
                emit_text("no memories");
            } else {
                for h in hits {
                    let mut flags = Vec::new();
                    if h.stale {
                        flags.push("stale");
                    }
                    if h.needs_update {
                        flags.push("needs_update");
                    }
                    if !h.latest {
                        flags.push("older");
                    }
                    if h.body_truncated {
                        flags.push("snippet");
                    }
                    let flags = if flags.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", flags.join(","))
                    };
                    println!(
                        "{}  {:.3}  R={:.2}  {}d{}  {}",
                        h.id,
                        h.score,
                        h.retention,
                        h.age_days,
                        flags,
                        h.path.join(" > ")
                    );
                    println!("{}", trim_body(&h.body, 400));
                    println!();
                }
            }
        }
        Command::Add {
            summary,
            parent,
            supersedes,
            links,
            file,
            body,
            hash_embed,
        } => {
            let project = resolve_project(project_arg)?;
            let body = read_body(file.as_ref(), body)?;
            let embedder = load_embedder(hash_embed)?;
            let added = add_solution_with_links(
                &project,
                embedder.as_ref(),
                &summary,
                &body,
                parent.as_deref(),
                supersedes.as_deref(),
                &links,
            )?;
            if json {
                emit_json(&added, pretty)?;
            } else {
                emit_text(format!("added {}", added.id));
            }
        }
        Command::Mem { cmd } => {
            let project = resolve_project(project_arg)?;
            match cmd {
                MemCmd::Tree => {
                    let tree = solution_tree(&project)?;
                    if json {
                        emit_json(&tree, pretty)?;
                    } else {
                        let text = format_tree(&tree, 0);
                        if text.is_empty() {
                            emit_text("no memories");
                        } else {
                            print!("{text}");
                        }
                    }
                }
                MemCmd::Show { id } => {
                    let view = show_solution(&project, &id)?;
                    if json {
                        emit_json(&view, pretty)?;
                    } else {
                        let revision = if view.latest { "latest" } else { "older" };
                        println!(
                            "{}  R={:.2}  {}d  {}  {}{}",
                            view.id,
                            view.retention,
                            view.age_days,
                            revision,
                            if view.stale { "stale " } else { "" },
                            if view.needs_update {
                                "needs_update"
                            } else {
                                "ok"
                            }
                        );
                        if let Some(parent) = &view.parent_id {
                            println!("parent       {parent}");
                        }
                        if let Some(supersedes) = &view.supersedes_id {
                            println!("supersedes   {supersedes}");
                        }
                        if !view.links.is_empty() {
                            println!("links        {}", view.links.join(", "));
                        }
                        println!("{}", view.summary);
                        println!("{}", view.body);
                    }
                }
            }
        }
        Command::Status => {
            let project = resolve_project(project_arg)?;
            let out = collect_status(&project)?;
            if json {
                emit_json(&out, pretty)?;
            } else {
                println!("root         {}", out.root);
                println!(
                    "db           {}{}",
                    out.db,
                    if out.db_exists { "" } else { " (missing)" }
                );
                println!("files        {}", out.files);
                println!("nodes        {}", out.nodes);
                println!("edges        {}", out.edges);
                println!("solutions    {}", out.solutions);
                println!("stale_days   {}", out.stale_days);
                println!("embedding_model {}", out.embedding_model);
                println!("hash_embed   {}", out.hash_embed);
                println!("require_model2vec {}", out.require_model2vec);
            }
        }
        Command::Config { cmd } => match cmd {
            ConfigCmd::Get => {
                let cfg = Config::load()?;
                if json {
                    emit_json(&cfg, pretty)?;
                } else {
                    emit_text(format_config(&cfg));
                }
            }
            ConfigCmd::Set { key, value } => {
                let mut cfg = Config::load()?;
                match key.as_str() {
                    "stale_days" => {
                        let stale_days: u32 = value.trim().parse().map_err(|_| {
                            anyhow::anyhow!("stale_days must be a positive integer")
                        })?;
                        cfg.stale_days = stale_days;
                    }
                    "embedding_model" => {
                        cfg.embedding_model = match cam::ops::parse_embed_model(&value)? {
                            cam::ops::EmbedChoice::Hash => Some("hash".to_string()),
                            cam::ops::EmbedChoice::Model(spec)
                                if spec == cam::memory::embed::DEFAULT_EMBED_MODEL =>
                            {
                                None
                            }
                            cam::ops::EmbedChoice::Model(spec) => Some(spec),
                        };
                    }
                    _ => bail!(
                        "unsupported config key `{key}`; supported keys: stale_days, embedding_model"
                    ),
                }
                cfg.save()?;
                if json {
                    emit_json(&cfg, pretty)?;
                } else {
                    emit_text(format_config(&cfg));
                }
            }
        },
    }
    Ok(())
}

fn print_ambiguous(ambiguous: &Ambiguous) {
    eprintln!("{}", ambiguous.message);
    for c in &ambiguous.candidates {
        println!(
            "{:.2}  {:<10} {}  {}:{}-{}",
            c.score, c.kind, c.id, c.file_path, c.start_line, c.end_line
        );
    }
    if ambiguous.total_candidates > ambiguous.candidates.len() {
        eprintln!(
            "(showing {} of {})",
            ambiguous.candidates.len(),
            ambiguous.total_candidates
        );
    }
}

fn resolve_ref_dir(dir: Option<RefDir>, callers: bool, callees: bool) -> Result<RefDir> {
    if callers {
        return Ok(RefDir::In);
    }
    if callees {
        return Ok(RefDir::Out);
    }
    dir.ok_or_else(|| anyhow::anyhow!("specify --dir in|out (or --callers / --callees)"))
}

fn read_body(file: Option<&PathBuf>, body: Option<String>) -> Result<String> {
    if let Some(body) = body {
        return Ok(body);
    }
    if let Some(path) = file {
        return Ok(fs::read_to_string(path)?);
    }
    let mut stdin = io::stdin();
    if stdin.is_terminal() {
        bail!("provide body via --body, --file, or stdin");
    }
    let mut buf = String::new();
    stdin.read_to_string(&mut buf)?;
    Ok(buf)
}

fn trim_body(body: &str, max: usize) -> String {
    cam::memory::clip_body(body, max).unwrap_or_else(|| body.to_string())
}

/// Explicit index/sync must be the only writer for this checkout. If a watcher
/// owns `.cam/incremental.lock`, it is already keeping the graph fresh.
fn acquire_incremental_writer(project: &Project) -> Result<IncrementalLock> {
    match IncrementalLock::try_acquire(project)? {
        Some(lock) => Ok(lock),
        None => bail!(
            "another cam process is watching {} (holds .cam/incremental.lock); \
             stop it or run the index from that process",
            project.root.display()
        ),
    }
}

fn format_sync(report: &cam::code::SyncReport) -> String {
    format!(
        "synced +{} ~{} -{}  ({} files, {} nodes, {} edges, {}ms)",
        report.files_added,
        report.files_modified,
        report.files_removed,
        report.files_checked,
        report.nodes,
        report.edges,
        report.duration_ms
    )
}

fn format_config(cfg: &Config) -> String {
    format!(
        "stale_days = {}\nembedding_model = {}",
        cfg.stale_days,
        cfg.embedding_model.as_deref().unwrap_or("default")
    )
}

fn collect_status(project: &Project) -> Result<StatusOut> {
    let db = project.db_path();
    let db_exists = db.is_file();
    let cfg = Config::load()?;
    let (files, nodes, edges, solutions) = if db_exists {
        let (files, nodes, edges) = graph_counts(project)?;
        let conn = cam::open_db(&db)?;
        (
            files,
            nodes,
            edges,
            cam::db::table_count(&conn, "solutions")?,
        )
    } else {
        (0, 0, 0, 0)
    };
    Ok(StatusOut {
        root: project.root.display().to_string(),
        db: db.display().to_string(),
        db_exists,
        files,
        nodes,
        edges,
        solutions,
        stale_days: cfg.stale_days,
        embedding_model: cam::ops::active_embed_label(false)?,
        hash_embed: cam::ops::env_flag("CAM_HASH_EMBED"),
        require_model2vec: std::env::var_os("CAM_REQUIRE_MODEL2VEC").is_some(),
    })
}

#[derive(Serialize)]
struct StatusOut {
    root: String,
    db: String,
    db_exists: bool,
    files: i64,
    nodes: i64,
    edges: i64,
    solutions: i64,
    stale_days: u32,
    embedding_model: String,
    hash_embed: bool,
    require_model2vec: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_error_maps_known_codes() {
        assert_eq!(
            classify_error(&anyhow::anyhow!("symbol not found: foo")),
            "not_found"
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("no project found")),
            "not_found"
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("ambiguous symbol `foo`")),
            "ambiguous"
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!(
                "code graph not indexed for /repo; run `cam index` (MCP cam_index) once, then retry"
            )),
            "not_indexed"
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("unsupported config key `foo`")),
            "usage"
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("stale_days must be a positive integer")),
            "usage"
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("parse ~/.cam/config.toml")),
            "config"
        );
        assert_eq!(classify_error(&anyhow::anyhow!("boom")), "error");
    }

    #[test]
    fn classify_error_detects_io_source() {
        let err = anyhow::Error::from(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
        assert_eq!(classify_error(&err), "io");
    }

    #[test]
    fn ref_dir_flags_win_and_choice_is_required() {
        assert!(matches!(
            resolve_ref_dir(None, true, false).unwrap(),
            RefDir::In
        ));
        assert!(matches!(
            resolve_ref_dir(None, false, true).unwrap(),
            RefDir::Out
        ));
        assert!(matches!(
            resolve_ref_dir(Some(RefDir::Out), false, false).unwrap(),
            RefDir::Out
        ));
        assert!(resolve_ref_dir(None, false, false).is_err());
    }

    #[test]
    fn trim_body_clips_on_char_boundary() {
        assert_eq!(trim_body("hello", 10), "hello");
        assert_eq!(trim_body("你好世界", 2), "你好…");
    }

    #[test]
    fn read_body_prefers_inline_body() {
        assert_eq!(read_body(None, Some("inline".into())).unwrap(), "inline");
    }
}
