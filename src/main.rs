mod cli;

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tacit::config::Service;
use tacit::config::project::Project;

use cli::ProjectArgs;
use cli::check::CheckArgs;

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
    /// List the rules, with each question and where it applies
    Rules {
        /// Only these rules
        rules: Vec<String>,
        /// The top-level tacit.yaml [default: the nearest one with `model`, here or in a folder above]
        #[arg(short, long)]
        config: Option<std::path::PathBuf>,
    },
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
        Command::Init { provider } => cli::init::run(&cwd, *provider).map(|()| ExitCode::SUCCESS),
        Command::Check(args) => cli::check::run(args, &cwd),
        Command::Eval { rules, project } => {
            cli::load(project, &cwd).and_then(|(loaded, replay)| {
                let Project {
                    root,
                    config,
                    rules: all,
                    other_projects,
                } = loaded;
                let cache = cli::cache(project, &root, &config.cache);
                cli::eval::run(&root, &config, all, rules, replay, &cache, &other_projects)
            })
        }
        Command::Rules { rules, config } => match config {
            Some(path) => Project::load(path),
            None => Project::find(&cwd),
        }
        .and_then(|project| cli::rules::run(&project.rules, rules)),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("tacit: {error:#}");
            ExitCode::from(2)
        }
    }
}
