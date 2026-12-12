mod eval;
mod init;
mod output;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use tacit::cache::Cache;
use tacit::changed::ChangedLines;
use tacit::config::Service;
use tacit::finder::find_candidates;
use tacit::project::{FILE_NAME, Project};
use tacit::provider::Provider;
use tacit::run::{Outcome, judge};
use tacit::systemone::SystemOne;

use output::Summary;

/// Lint rules for the judgment calls your linter can't make.
#[derive(Parser)]
#[command(name = "tacit", version, arg_required_else_help = true)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a starter tacit.yaml in the current folder
    Init {
        /// Who serves the model: typesafe, cloudflare or foundry
        #[arg(long, value_name = "NAME")]
        provider: Service,
    },
    /// Check code against the rules
    Check(CheckArgs),
    /// Check rules against their labeled examples
    Eval {
        /// Only these rules
        rules: Vec<String>,
        #[command(flatten)]
        project: ProjectArgs,
    },
}

/// Options for any command that loads a project.
#[derive(clap::Args)]
struct ProjectArgs {
    /// The top-level tacit.yaml [default: the nearest one with `model`, here or in a folder above]
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Judge from the cache only; needs no API key
    #[arg(long, conflicts_with = "no_cache")]
    replay: bool,

    /// Ask the model again instead of using cached judgments; the new answers replace them
    #[arg(long)]
    no_cache: bool,

    /// Spend at most this much on model calls
    #[arg(long, value_name = "USD")]
    max_cost_usd: Option<f64>,

    /// Use another provider than the config: typesafe, cloudflare or foundry
    #[arg(long, value_name = "NAME")]
    provider: Option<Service>,

    /// Use another model than the config
    #[arg(long)]
    model: Option<String>,
}

#[derive(clap::Args)]
struct CheckArgs {
    /// Files or directories to check
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,

    /// Only check code changed since this git ref
    #[arg(long, value_name = "REF")]
    changed: Option<String>,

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

    #[command(flatten)]
    project: ProjectArgs,
}

/// Exit codes: 0 = fine, 1 = findings that should fail the run, 2 = Tacit
/// itself could not do its job.
fn main() -> ExitCode {
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            eprintln!("tacit: {error}");
            return ExitCode::from(2);
        }
    };
    let result = match &Args::parse().command {
        Command::Init { provider } => init::run(&cwd, *provider).map(|()| ExitCode::SUCCESS),
        Command::Check(args) => check(args, &cwd),
        Command::Eval { rules, project } => load(project, &cwd).and_then(|(loaded, replay)| {
            let Project {
                root,
                config,
                rules: all,
                other_projects,
            } = loaded;
            let cache = cache(project, &root, &config.cache);
            eval::run(&root, &config, all, rules, replay, &cache, &other_projects)
        }),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("tacit: {error:#}");
            ExitCode::from(2)
        }
    }
}

/// Read the provider's API key and the like from the nearest .env, here or in a
/// folder above. Variables already set, as in CI, win over the file.
fn load_dotenv() {
    match dotenvy::dotenv() {
        Ok(_) => {}
        Err(error) if error.not_found() => {}
        Err(error) => eprintln!("tacit: warning: .env was not read: {error}"),
    }
}

/// Where judgments are cached, honoring `--no-cache`.
fn cache(args: &ProjectArgs, root: &Path, dir: &Path) -> Cache {
    let cache = Cache::new(root.join(dir));
    if args.no_cache {
        cache.without_reads()
    } else {
        cache
    }
}

/// The project, with the command-line settings applied, and whether to replay.
fn load(args: &ProjectArgs, cwd: &Path) -> Result<(Project, bool)> {
    load_dotenv();
    let mut project = match &args.config {
        Some(path) => Project::load(path)?,
        None => Project::find(cwd)?,
    };
    if let Some(provider) = args.provider {
        project.config.provider = provider;
    }
    if let Some(model) = &args.model {
        project.config.model = model.clone();
    }
    if let Some(cost) = args.max_cost_usd {
        project.config.max_cost_usd = cost;
    }
    project.config.validate()?;
    Ok((project, args.replay))
}

fn check(args: &CheckArgs, cwd: &Path) -> Result<ExitCode> {
    let started = Instant::now();
    let (
        Project {
            root,
            config,
            rules,
            other_projects,
        },
        replay,
    ) = load(&args.project, cwd)?;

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

    let provider = if replay || candidates.is_empty() {
        None
    } else {
        Some(SystemOne::from_env(&config)?)
    };
    let model = config.model_id();
    let report = judge(
        &rules,
        &candidates,
        &model,
        &cache(&args.project, &root, &config.cache),
        provider.as_ref().map(|provider| provider as &dyn Provider),
        config.max_cost_usd,
        config.max_parallelism,
    )?;
    let findings = report.findings(&rules, &candidates);

    for error in &report.errors {
        eprintln!("tacit: {error}");
    }
    if !args.silent {
        let summary = Summary {
            files: found.files_scanned,
            rules: rules.len(),
            model: &model,
            elapsed: started.elapsed(),
            skipped: &found.skipped,
            coverage: args.coverage,
        };
        let out = output::render(&findings, &report, &candidates, &summary, &root, args.quiet)?;
        print!("{out}");
    }

    let count = |outcome| findings.iter().filter(|f| f.outcome == outcome).count();
    let warnings = count(Outcome::Warning);
    let too_many_warnings =
        (args.deny_warnings && warnings > 0) || args.max_warnings.is_some_and(|max| warnings > max);
    Ok(if report.failed() > 0 {
        ExitCode::from(2)
    } else if count(Outcome::Error) > 0 || too_many_warnings {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}
