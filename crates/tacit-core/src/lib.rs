//! The Tacit pipeline: rules -> candidates -> cache -> provider -> thresholds.

pub mod cache;
pub mod candidate;
pub mod changed;
pub mod config;
pub mod finder;
mod function;
pub mod problem;
pub mod project;
pub mod provider;
pub mod rule;
pub mod run;
pub mod yaml;
