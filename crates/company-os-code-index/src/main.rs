use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use company_os_code_index::embed::{Embedder, Ollama};
use company_os_code_index::search::{search, Mode, Query};
use company_os_code_index::store::{default_path, Store};
use company_os_code_index::sync::{embed_missing, sync};
use company_os_code_index::{grep::grep, mcp};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Local code search. Nothing leaves this machine.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Checkout to work on.
    #[arg(long, global = true, default_value = ".")]
    root: PathBuf,
    /// Index file (default: $CODE_INDEX_DB, else the user state directory).
    #[arg(long, global = true)]
    db: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    Hybrid,
    Keyword,
    Vector,
}

#[derive(Subcommand)]
enum Command {
    /// Index what changed.
    Sync {
        /// Also compute missing vectors. Slow the first time; safe to interrupt.
        #[arg(long)]
        embed: bool,
        /// Stop after this many vectors.
        #[arg(long, default_value_t = usize::MAX, hide_default_value = true)]
        max_chunks: usize,
    },
    /// Find code by meaning or keywords.
    Search {
        query: String,
        #[arg(long, value_enum, default_value = "hybrid")]
        mode: ModeArg,
        /// Only this file or directory, relative to the checkout.
        #[arg(long)]
        path: Option<String>,
        #[arg(long, default_value_t = 8)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Find lines matching exact text, or a regular expression with -e.
    Grep {
        pattern: String,
        #[arg(short = 'e', long)]
        regex: bool,
        #[arg(long)]
        path: Option<String>,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
    },
    /// Show what is indexed.
    Status,
    /// Keep the index fresh until interrupted.
    Watch {
        #[arg(long, default_value_t = 180)]
        interval_secs: u64,
        #[arg(long)]
        embed: bool,
    },
    /// Serve the index to an agent over stdio (Model Context Protocol).
    Mcp,
    /// Forget this checkout.
    Remove,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = cli
        .root
        .canonicalize()
        .with_context(|| format!("no such checkout: {}", cli.root.display()))?;
    let mut store = Store::open(&cli.db.map_or_else(default_path, Ok)?)?;
    let embedder = Ollama::default();
    match cli.command {
        Command::Sync { embed, max_chunks } => {
            let (namespace, report) = sync(&mut store, &root)?;
            println!(
                "{} files; {} updated, {} removed",
                report.files, report.updated, report.removed
            );
            if embed {
                let done = embed_missing(
                    &mut store,
                    namespace,
                    &root,
                    &embedder,
                    max_chunks,
                    |done, total| eprintln!("embedded {done}/{total}"),
                )?;
                println!("{done} vectors added");
            }
        }
        Command::Search {
            query,
            mode,
            path,
            limit,
            json,
        } => {
            let query = Query {
                text: &query,
                mode: match mode {
                    ModeArg::Hybrid => Mode::Hybrid,
                    ModeArg::Keyword => Mode::Keyword,
                    ModeArg::Vector => Mode::Vector,
                },
                within: path.as_deref(),
                limit,
            };
            let (namespace, _) = sync(&mut store, &root)?;
            let results = search(&store, namespace, &root, &embedder, query)?;
            if json {
                println!("{}", serde_json::to_string(&results)?);
            } else {
                for hit in &results.hits {
                    println!(
                        "{}:{}-{}  [{}]",
                        hit.path,
                        hit.start_line,
                        hit.end_line,
                        hit.signals.join("+")
                    );
                }
                if let Some(note) = results.note {
                    eprintln!("note: {note}");
                }
            }
        }
        Command::Grep {
            pattern,
            regex,
            path,
            limit,
        } => {
            let (namespace, _) = sync(&mut store, &root)?;
            for hit in grep(
                &store,
                namespace,
                &root,
                &pattern,
                !regex,
                path.as_deref(),
                limit,
            )? {
                println!("{}:{}:{}", hit.path, hit.line, hit.text);
            }
        }
        Command::Status => match store.namespace(&root)? {
            Some(namespace) => println!(
                "{}",
                serde_json::to_string_pretty(&store.status(namespace, &embedder.space())?)?
            ),
            None => println!("not indexed: {}", root.display()),
        },
        Command::Watch {
            interval_secs,
            embed,
        } => loop {
            // One bad pass (a file vanishing, Ollama restarting) must not end
            // the watch.
            if let Err(error) = watch_pass(
                &mut store,
                &root,
                embed.then_some(&embedder as &dyn Embedder),
            ) {
                eprintln!("sync failed: {error:#}");
            }
            std::thread::sleep(Duration::from_secs(interval_secs.max(1)));
        },
        Command::Mcp => mcp::serve(
            &mut store,
            &root,
            &embedder,
            std::io::stdin().lock(),
            std::io::stdout().lock(),
        )?,
        Command::Remove => {
            if let Some(namespace) = store.namespace(&root)? {
                store.remove(namespace)?;
            }
            println!("forgot {}", root.display());
        }
    }
    Ok(())
}

fn watch_pass(store: &mut Store, root: &Path, embedder: Option<&dyn Embedder>) -> Result<()> {
    let (namespace, report) = sync(store, root)?;
    if report.updated + report.removed > 0 {
        println!("{} updated, {} removed", report.updated, report.removed);
    }
    if let Some(embedder) = embedder {
        embed_missing(store, namespace, root, embedder, usize::MAX, |_, _| {})?;
    }
    Ok(())
}
