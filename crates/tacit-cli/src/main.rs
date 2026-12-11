mod eval;
mod output;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use tacit_core::cache::Cache;
use tacit_core::changed::ChangedLines;
use tacit_core::config::{Config, ProviderKind};
use tacit_core::finder::find_candidates;
use tacit_core::problem::Problems;
use tacit_core::project::{FILE_NAME, Project};
use tacit_core::run::{Outcome, judge};

use output::Summary;

/// Lint rules for the judgment calls your linter can't make.
#[derive(Parser)]
#[command(name = "tacit", version)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,

    /// Files or directories to check
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,

    /// The top-level tacit.yaml [default: the nearest one with `provider`, here or in a folder above]
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,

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

    /// List every file that was not asked about, and why
    #[arg(long)]
    coverage: bool,

    /// Show nothing; only set the exit code
    #[arg(long)]
    silent: bool,

    /// Spend at most this much on model calls
    #[arg(long, value_name = "USD", global = true)]
    max_cost_usd: Option<f64>,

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
            match error.downcast_ref::<Problems>() {
                Some(problems) => {
                    eprint!("{}", output::render_problems(problems));
                    let count = problems.0.len();
                    let noun = if count == 1 { "problem" } else { "problems" };
                    eprintln!("tacit: {count} {noun} in tacit.yaml; nothing was checked");
                }
                None => eprintln!("tacit: {error:#}"),
            }
            ExitCode::from(2)
        }
    }
}

fn run(args: &Args) -> Result<ExitCode> {
    let started = Instant::now();
    let cwd = std::env::current_dir()?;
    let Project {
        root,
        mut config,
        rules,
        other_projects,
    } = match &args.config {
        Some(path) => Project::load(path)?,
        None => Project::find(&cwd)?,
    };
    apply_options(&mut config, args)?;
    if let Some(Command::Eval { rules: only }) = &args.command {
        return eval::run(&root, &config, rules, only, args.replay, &other_projects);
    }

    // Paths on the command line are relative to the current directory.
    let paths: Vec<PathBuf> = args.paths.iter().map(|path| cwd.join(path)).collect();
    for path in &paths {
        let Ok(path) = path.canonicalize() else {
            continue;
        };
        if let Some(other) = other_projects.iter().find(|other| path.starts_with(other)) {
            bail!(
                "{} belongs to the project of {}; run tacit in that folder",
                path.display(),
                other.join(FILE_NAME).display()
            );
        }
    }
    let found = find_candidates(&root, &paths, &rules, &config.excluded()?, &other_projects)?;
    let mut candidates = found.candidates;
    if let Some(reference) = &args.changed {
        let changed = ChangedLines::since(&root, reference)?;
        candidates.retain(|candidate| changed.touches(candidate));
    }

    let provider = if args.replay || candidates.is_empty() {
        None
    } else {
        Some(tacit_providers::from_env(
            config.provider,
            &config.model,
            config.long_context,
        )?)
    };
    let report = judge(
        &rules,
        &candidates,
        &config.model,
        &Cache::new(root.join(&config.cache)),
        provider.as_deref(),
        config.max_cost_usd,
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
            skipped: &found.skipped,
            coverage: args.coverage,
        };
        print!("{}", output::render(&report, &summary, &root, args.quiet)?);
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

/// Settings given on the command line win over tacit.yaml.
fn apply_options(config: &mut Config, args: &Args) -> Result<()> {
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
    if let Some(cost) = args.max_cost_usd {
        config.max_cost_usd = cost;
    }
    config.validate()
}
