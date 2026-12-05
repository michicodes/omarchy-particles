mod config;
mod render;
mod sim;
mod wayland;

use anyhow::Result;
use clap::Parser;

use crate::config::{Cli, Config, DEFAULT_CONFIG_TOML};

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let cli = Cli::parse();
    if cli.print_default_config {
        print!("{DEFAULT_CONFIG_TOML}");
        return Ok(());
    }

    let cfg = Config::load(cli)?;
    wayland::run(cfg)
}
