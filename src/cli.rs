//! The `tacit` command line: one module per subcommand, and what they share.

pub mod check;
pub mod eval;
pub mod init;
mod output;
pub mod rules;

use std::path::{Path, PathBuf};

use anyhow::Result;
use tacit::config::Service;
use tacit::config::project::Project;
use tacit::judge::cache::Cache;

/// Options for any command that loads a project.
#[derive(clap::Args)]
pub struct ProjectArgs {
    /// The top-level tacit.yaml [default: the nearest one with `model`, here or in a folder above]
    #[arg(short, long)]
    pub config: Option<PathBuf>,

    /// Judge from the cache only; needs no API key
    #[arg(long, conflicts_with = "no_cache")]
    pub replay: bool,

    /// Ask the model again instead of using cached judgments; the new answers replace them
    #[arg(long)]
    pub no_cache: bool,

    /// Spend at most this much on model calls
    #[arg(long, value_name = "USD")]
    pub max_cost_usd: Option<f64>,

    /// Use another provider than the config: typesafe, cloudflare or foundry
    #[arg(long, value_name = "NAME")]
    pub provider: Option<Service>,

    /// Use another model than the config
    #[arg(long)]
    pub model: Option<String>,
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
pub fn cache(args: &ProjectArgs, root: &Path, dir: &Path) -> Cache {
    let cache = Cache::new(root.join(dir));
    if args.no_cache {
        cache.without_reads()
    } else {
        cache
    }
}

/// The project, with the command-line settings applied, and whether to replay.
pub fn load(args: &ProjectArgs, cwd: &Path) -> Result<(Project, bool)> {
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
