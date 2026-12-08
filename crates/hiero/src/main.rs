mod cli;
mod config;
mod copy;
mod git;
mod keys;
mod notify;
mod paths;
mod theme;
mod widgets;
mod workflow;
mod workspace;
mod ws_app;
mod ws_tui;
mod ws_ui;

use anyhow::Result;
use clap::{Parser, Subcommand};
use hc_client::Client;

#[derive(Parser)]
#[command(
    name = "hiero",
    version,
    about = "A terminal workspace on top of herdr-core",
    long_about = "A terminal workspace on top of herdr-core.\n\n\
        Run `hiero` with no command to open the workspace: a sidebar of projects and named \
        workspaces, and tabs and splits of terminals (nvim, Claude Code, shells) that keep \
        running when you quit. Hiero's keys sit behind a prefix key (default ctrl+b); press \
        the prefix then ? for help."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Open the workspace even from inside one of Hiero's own panes.
    #[arg(long)]
    nested: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Low-level checks against the running core.
    #[command(subcommand)]
    Debug(cli::debug::Debug),
    /// Workspaces: projects, named workspaces, tabs and panes.
    #[command(subcommand)]
    Ws(cli::ws::WsCmd),
    /// Open and close panes of the live workspace, from inside a pane.
    #[command(subcommand)]
    Pane(cli::pane::PaneCmd),
    /// Hiero's settings file.
    Config {
        #[command(subcommand)]
        action: Option<cli::ConfigCmd>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    init_logging(cli.command.is_none());
    let config_error = match config::load() {
        Ok(cfg) => {
            config::set(cfg);
            None
        }
        Err(e) => Some(e),
    };
    match cli.command {
        None => {
            if !cli.nested
                && let Some(place) = inside_hiero().await
            {
                eprintln!(
                    "You're already inside Hiero ({place}). Use the prefix key then w to switch \
                     workspaces, or run `hiero --nested` to open it here anyway."
                );
                std::process::exit(2);
            }
            ws_tui::run(config_error).await
        }
        Some(Command::Config { action }) => cli::config_cmd(action, config_error),
        Some(Command::Debug(d)) => cli::debug::run(d).await,
        Some(Command::Ws(w)) => cli::ws::run(w).await,
        Some(Command::Pane(p)) => cli::pane::run(p).await,
    }
}

/// The workspace screen logs to a file (stderr would draw over the screen); commands
/// log to stderr.
fn init_logging(screen: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_env("HIERO_LOG").unwrap_or_else(|_| "warn".into());
    if screen {
        let dir = config::state_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("hiero.log");
        // Start over past 5 MB.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 5 * 1024 * 1024) {
            let _ = std::fs::rename(&path, dir.join("hiero.log.old"));
        }
        if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file))
                .init();
            return;
        }
    }
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
}

/// Where this process runs if it is inside one of Hiero's own panes:
/// "project › workspace", or a generic name when the doc can't say.
async fn inside_hiero() -> Option<String> {
    let mut pane = std::env::var(ws_app::ENV_PANE).ok().filter(|s| !s.is_empty());
    let me = if pane.is_none() {
        // Panes started before HIERO_PANE existed carry only the label.
        Some(std::env::var("HC_TERMINAL_ID").ok().filter(|s| !s.is_empty())?)
    } else {
        None
    };
    let hc = tokio::time::timeout(std::time::Duration::from_secs(2), Client::connect())
        .await
        .ok()
        .and_then(Result::ok);
    if let Some(me) = me {
        pane = hc.as_ref()?.get(&me).await.ok()?.labels.get(ws_app::LABEL_PANE).cloned();
    }
    let pane = pane?;
    let name = async {
        let doc = workspace::load(hc.as_ref()?).await.ok()?;
        doc.projects.iter().find_map(|p| {
            p.workspaces
                .iter()
                .find(|w| w.panes().iter().any(|x| x.id == pane))
                .map(|w| format!("{} › {}", p.name, w.name))
        })
    }
    .await;
    Some(name.unwrap_or_else(|| "a Hiero pane".into()))
}
