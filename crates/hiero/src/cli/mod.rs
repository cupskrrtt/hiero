pub mod debug;
pub mod pane;
pub mod ws;

use crate::config;
use anyhow::Result;
use clap::Subcommand;

#[derive(Subcommand)]
pub enum ConfigCmd {
    /// Print where the file is.
    Path,
    /// Write a commented starting file (keeps an existing one).
    Init,
    /// Check the file and print the settings in effect.
    Show,
}

pub fn config_cmd(action: Option<ConfigCmd>, error: Option<String>) -> Result<()> {
    let path = config::config_path();
    match action.unwrap_or(ConfigCmd::Show) {
        ConfigCmd::Path => println!("{}", path.display()),
        ConfigCmd::Init => {
            if path.exists() {
                println!("{} already exists; left as is", path.display());
            } else {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&path, config::DEFAULT_TOML)?;
                println!("wrote {}", path.display());
            }
        }
        ConfigCmd::Show => {
            if let Some(e) = error {
                anyhow::bail!("{e}");
            }
            let exists = if path.exists() { "" } else { " (not created yet; defaults in effect)" };
            println!("# {}{exists}", path.display());
            if let Some(w) = config::get().ignored_warning() {
                println!("# warning: {w}");
            }
            print!("{}", toml::to_string_pretty(config::get())?);
            println!("# logs: {}", config::state_dir().join("hiero.log").display());
        }
    }
    Ok(())
}
