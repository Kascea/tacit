//! Decision-model clients.

mod typesafe;

use anyhow::{Context, Result, bail};
use tacit_core::config::ProviderKind;
use tacit_core::provider::Provider;

pub use typesafe::TypeSafe;

/// Create the configured provider. Credentials come from the environment only.
pub fn from_env(kind: ProviderKind, model: &str, long_context: bool) -> Result<Box<dyn Provider>> {
    match kind {
        ProviderKind::Typesafe => {
            let key = std::env::var("TYPESAFE_API_KEY")
                .ok()
                .filter(|key| !key.trim().is_empty())
                .context(
                    "TYPESAFE_API_KEY is not set (use --replay to judge from the cache only)",
                )?;
            // Deliberately not a config setting: a pull request could use it
            // to send the API key and the code to another server.
            let base_url = std::env::var("TYPESAFE_BASE_URL")
                .unwrap_or_else(|_| typesafe::DEFAULT_BASE_URL.to_string());
            Ok(Box::new(TypeSafe::new(
                &base_url,
                key.trim(),
                model,
                long_context,
            )))
        }
        ProviderKind::Foundry | ProviderKind::Laya => {
            bail!("the {kind:?} provider is not implemented yet; use \"typesafe\"")
        }
    }
}
