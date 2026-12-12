//! `tacit check`: judge code against the rules and report findings.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Result, bail};
use tacit::config::project::{FILE_NAME, Project};
use tacit::judge::{Outcome, judge};
use tacit::provider::Provider;
use tacit::provider::systemone::SystemOne;
use tacit::rules::changed::ChangedLines;
use tacit::rules::finder::find_candidates;

use super::output::{self, Summary};
use super::{ProjectArgs, cache, load};

#[derive(clap::Args)]
pub struct CheckArgs {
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

pub fn run(args: &CheckArgs, cwd: &Path) -> Result<ExitCode> {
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
        let Ok(path) = dunce::canonicalize(path) else {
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
