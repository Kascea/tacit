mod eval;
mod output;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use tacit_core::cache::Cache;
use tacit_core::changed::ChangedLines;
use tacit_core::config::{Config, ProviderKind};
use tacit_core::finder::find_candidates;
use tacit_core::rule::load_rules;
use tacit_core::run::{Outcome, judge};

use output::{Format, Summary};

/// Lint rules for the judgment calls your linter can't make.
#[derive(Parser)]
#[command(name = "tacit", version)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,

    /// Files or directories to check
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,

    /// Config file [default: tacit.json or tacit.yaml in the current directory]
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,

    /// Output format
    #[arg(short, long, value_enum, default_value_t = Format::Default)]
    format: Format,

    /// Only check code changed since this git ref
    #[arg(long, value_name = "REF")]
    changed: Option<String>,

    /// Judge from the cache only; needs no API key
    #[arg(long, global = true)]
    replay: bool,

    /// Fail when there are warnings
    #[arg(long)]
    deny_warnings: bool,

    /// Fail when there are more than N warnings
    #[arg(long, value_name = "N")]
    max_warnings: Option<usize>,

    /// Show errors only
    #[arg(long)]
    quiet: bool,

    /// Show nothing; only set the exit code
    #[arg(long)]
    silent: bool,

    /// Spend at most this much on model calls
    #[arg(long, value_name = "USD", global = true)]
    budget_usd: Option<f64>,

    /// Use another provider than the config
    #[arg(long, value_enum, global = true)]
    provider: Option<ProviderArg>,

    /// Use another model than the config
    #[arg(long, global = true)]
    model: Option<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Check rules against their labeled examples
    Eval {
        /// Only these rules
        rules: Vec<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ProviderArg {
    Typesafe,
    Foundry,
    Laya,
}

/// Exit codes: 0 = fine, 1 = findings that should fail the run, 2 = Tacit
/// itself could not do its job.
fn main() -> ExitCode {
    match run(&Args::parse()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("tacit: {error:#}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &Args) -> Result<ExitCode> {
    let started = Instant::now();
    let config_path = match &args.config {
        Some(path) => path.clone(),
        None => find_config()?,
    };
    let config = load_config(&config_path, args)?;
    let root = config_path
        .canonicalize()?
        .parent()
        .context("the config file has no parent directory")?
        .to_path_buf();
    let rules = load_rules(&root.join(&config.rules), &config.overrides)?;
    if let Some(Command::Eval { rules: only }) = &args.command {
        return eval::run(&root, &config, rules, only, args.replay);
    }

    // Paths on the command line are relative to the current directory.
    let cwd = std::env::current_dir()?;
    let paths: Vec<PathBuf> = args.paths.iter().map(|path| cwd.join(path)).collect();
    let found = find_candidates(&root, &paths, &rules, &config.excluded()?)?;
    let mut candidates = found.candidates;
    if let Some(reference) = &args.changed {
        let changed = ChangedLines::since(&root, reference)?;
        candidates.retain(|candidate| changed.touches(candidate));
    }

    let provider = if args.replay || candidates.is_empty() {
        None
    } else {
        Some(tacit_providers::from_env(config.provider, &config.model)?)
    };
    let report = judge(
        &rules,
        &candidates,
        &config.model,
        &Cache::new(root.join(&config.cache)),
        provider.as_deref(),
        &config.budget,
    )?;

    for error in &report.errors {
        eprintln!("tacit: {error}");
    }
    if !args.silent {
        let summary = Summary {
            files: found.files_scanned,
            rules: rules.len(),
            model: &config.model,
            elapsed: started.elapsed(),
        };
        print!(
            "{}",
            output::render(args.format, &report, &summary, &root, args.quiet)?
        );
    }

    let warnings = report.count(Outcome::Warning);
    let too_many_warnings =
        (args.deny_warnings && warnings > 0) || args.max_warnings.is_some_and(|max| warnings > max);
    Ok(if report.failed > 0 {
        ExitCode::from(2)
    } else if report.count(Outcome::Error) > 0 || too_many_warnings {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn find_config() -> Result<PathBuf> {
    for name in ["tacit.json", "tacit.yaml"] {
        if Path::new(name).exists() {
            return Ok(name.into());
        }
    }
    bail!("no tacit.json or tacit.yaml in the current directory (or pass --config)")
}

fn load_config(path: &Path, args: &Args) -> Result<Config> {
    let mut config = Config::load(path)?;
    if let Some(provider) = args.provider {
        config.provider = match provider {
            ProviderArg::Typesafe => ProviderKind::Typesafe,
            ProviderArg::Foundry => ProviderKind::Foundry,
            ProviderArg::Laya => ProviderKind::Laya,
        };
    }
    if let Some(model) = &args.model {
        config.model = model.clone();
    }
    if let Some(budget) = args.budget_usd {
        config.budget.max_cost_usd = budget;
    }
    config.validate()?;
    Ok(config)
}
