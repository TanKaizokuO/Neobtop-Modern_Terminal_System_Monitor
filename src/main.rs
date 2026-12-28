use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use neobtop::{alerts, collect::Collector, config, export, history, recorder, ui, util};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser)]
#[command(version, about = "A system monitor with first-class GPUs, history, containers and alerts")]
struct Cli {
    /// Settings file to use instead of the usual one
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,
    /// Hide every action that changes something
    #[arg(long)]
    read_only: bool,
    /// Show made-up data, including GPUs this machine doesn't have
    #[arg(long)]
    demo: bool,
    /// Start with the short tour of the main keys
    #[arg(long)]
    tour: bool,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print the machine's state as JSON
    Json {
        /// Keep printing, one line every N seconds
        #[arg(long, value_name = "SECONDS")]
        watch: Option<u64>,
        /// Don't mask likely secrets in command lines
        #[arg(long)]
        raw_commands: bool,
    },
    /// Record history and check alerts in the background
    Recorder {
        #[command(subcommand)]
        action: RecorderCmd,
    },
    /// See or delete saved history
    History {
        #[command(subcommand)]
        action: HistoryCmd,
    },
    /// Show where settings live, an example file, or the alert metrics
    Config {
        #[arg(long)]
        example: bool,
        #[arg(long)]
        metrics: bool,
    },
}

#[derive(Subcommand)]
enum RecorderCmd {
    /// Start it now and at every login
    Enable,
    /// Stop it and don't start it again
    Disable,
    Status,
    /// Record in this terminal until stopped
    Run,
}

#[derive(Subcommand)]
enum HistoryCmd {
    Info,
    /// Delete all saved history
    Clear,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let mut cfg = config::Config::load(cli.config)?;
    cfg.locked = cli.read_only || cli.demo;
    cfg.read_only |= cfg.locked;
    match cli.command {
        None => ui::run(cfg, cli.demo, cli.tour),
        Some(Cmd::Json { watch, raw_commands }) => {
            let mut c = Collector::new()?;
            loop {
                // CPU use is a difference between two readings, so it needs a moment.
                std::thread::sleep(Duration::from_secs(watch.unwrap_or(1).max(1)));
                let line = export::json(&c.sample(), raw_commands)?;
                // The reader closing the pipe is a normal way to stop.
                if writeln!(std::io::stdout(), "{line}").is_err() || watch.is_none() {
                    return Ok(());
                }
            }
        }
        Some(Cmd::Recorder { action }) => match action {
            RecorderCmd::Enable => recorder::enable(),
            RecorderCmd::Disable => recorder::disable(),
            RecorderCmd::Run => recorder::run(&cfg),
            RecorderCmd::Status => {
                println!("{}", if recorder::is_enabled() { "The recorder is on." } else { "The recorder is off. Turn it on with: neobtop recorder enable" });
                Ok(())
            }
        },
        Some(Cmd::History { action }) => {
            let dir = config::history_dir().context("no home folder")?;
            match action {
                HistoryCmd::Info => {
                    let (files, size, oldest) = history::Reader::new(&dir).stats();
                    println!("{}\n{files} files, {}", dir.display(), util::bytes(size));
                    if let Some(t) = oldest {
                        println!("oldest: {}", util::clock(t, "%a %d %b %Y, %H:%M"));
                    }
                }
                HistoryCmd::Clear => println!("Removed {} files.", history::clear(&dir)?),
            }
            Ok(())
        }
        Some(Cmd::Config { example, metrics }) => {
            if example {
                print!("{}", config::EXAMPLE);
            } else if metrics {
                for (n, d) in alerts::METRICS {
                    println!("{n:18} {d}");
                }
            } else if let Some(p) = config::path() {
                println!("{}{}", p.display(), if p.exists() { "" } else { "  (not created yet; `neobtop config --example` prints a starting point)" });
            }
            Ok(())
        }
    }
}
