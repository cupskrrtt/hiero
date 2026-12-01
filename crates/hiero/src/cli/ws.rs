use crate::{paths, workspace, ws_app, ws_tui};
use anyhow::Result;
use clap::Subcommand;
use hc_client::Client;

#[derive(Subcommand)]
pub enum WsCmd {
    /// Print the tree: projects, workspaces, tabs and panes.
    List,
    /// Add a project.
    AddProject {
        name: String,
        /// Project folder (default: the current folder).
        #[arg(long)]
        root: Option<std::path::PathBuf>,
    },
    /// Add a workspace to a project.
    Add {
        project: String,
        name: String,
        /// Workspace folder (default: the project's folder).
        #[arg(long)]
        folder: Option<std::path::PathBuf>,
    },
    /// Rename a project (`<project> <new-name>`) or a workspace (`<project> <workspace> <new-name>`).
    Rename {
        #[arg(num_args = 2..=3, required = true)]
        args: Vec<String>,
    },
    /// Remove a project (`<project>`) or a workspace (`<project> <workspace>`)
    /// and end the programs in it.
    Rm {
        #[arg(num_args = 1..=2, required = true)]
        args: Vec<String>,
        /// Leave the programs running.
        #[arg(long)]
        keep: bool,
    },
    /// Move a project (`<project> up|down`) or a workspace (`<project> <workspace> up|down`).
    Move {
        #[arg(num_args = 2..=3, required = true)]
        args: Vec<String>,
    },
}

/// An existing folder, as an absolute path.
fn existing_dir(p: &std::path::Path) -> Result<String> {
    let abs = paths::canonical(p).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
    if !std::path::Path::new(&abs).is_dir() {
        anyhow::bail!("{abs} is not a folder");
    }
    Ok(abs)
}

pub async fn run(cmd: WsCmd) -> Result<()> {
    use workspace::{Move, WsOp, new_id};
    let hc = Client::connect().await?;
    let doc = workspace::load(&hc).await.map_err(anyhow::Error::msg)?;
    let project = |name: &str| {
        doc.project_by_name(name).ok_or_else(|| anyhow::anyhow!("no project named \"{name}\""))
    };
    let op = match cmd {
        WsCmd::List => {
            print!("{}", workspace::render_tree(&doc));
            return Ok(());
        }
        WsCmd::AddProject { name, root } => {
            let root = match root {
                Some(r) => r,
                None => std::env::current_dir()?,
            };
            WsOp::AddProject { id: new_id("p"), name, root: existing_dir(&root)? }
        }
        WsCmd::Add { project: pname, name, folder } => {
            let p = project(&pname)?;
            let folder = match folder {
                Some(f) => existing_dir(&f)?,
                None => existing_dir(std::path::Path::new(&p.root))?,
            };
            WsOp::AddWorkspace {
                project: p.id.clone(),
                id: new_id("w"),
                name,
                folder,
                tab_id: new_id("t"),
                pane_id: new_id("n"),
            }
        }
        WsCmd::Rename { args } => {
            let p = project(&args[0])?;
            match &args[..] {
                [_, new] => WsOp::RenameProject { id: p.id.clone(), name: new.clone() },
                [_, w, new] => WsOp::RenameWorkspace { id: find_ws(p, w)?, name: new.clone() },
                _ => unreachable!("clap allows 2 or 3 arguments"),
            }
        }
        WsCmd::Rm { args, keep } => {
            let p = project(&args[0])?;
            let (op, wss): (WsOp, Vec<&workspace::Workspace>) = match &args[..] {
                [_] => (WsOp::DeleteProject { id: p.id.clone() }, p.workspaces.iter().collect()),
                [_, w] => {
                    let id = find_ws(p, w)?;
                    let w = p.workspaces.iter().find(|x| x.id == id).expect("found above");
                    (WsOp::DeleteWorkspace { id }, vec![w])
                }
                _ => unreachable!("clap allows 1 or 2 arguments"),
            };
            // Its programs: the ones the document knows, and any labelled with it.
            let mut terms: Vec<String> = Vec::new();
            if !keep {
                for w in &wss {
                    terms.extend(w.all_panes().iter().filter_map(|p| p.terminal.clone()));
                    let labels = hc_client::Labels::from([(ws_app::LABEL_WS.to_string(), w.id.clone())]);
                    if let Ok(list) = hc.list(false, &labels).await {
                        terms.extend(list.terminals.into_iter().map(|t| t.address));
                    }
                }
                terms.sort();
                terms.dedup();
            }
            workspace::update(&hc, &[op]).await.map_err(anyhow::Error::msg)?;
            println!("ok");
            for addr in terms {
                ws_tui::kill_and_remove(&hc, &addr).await;
            }
            return Ok(());
        }
        WsCmd::Move { args } => {
            let p = project(&args[0])?;
            let dir = match args.last().map(String::as_str) {
                Some("up") => Move::Up,
                Some("down") => Move::Down,
                _ => anyhow::bail!("the last argument must be up or down"),
            };
            match &args[..] {
                [_, _] => WsOp::MoveProject { id: p.id.clone(), dir },
                [_, w, _] => WsOp::MoveWorkspace { id: find_ws(p, w)?, dir },
                _ => unreachable!("clap allows 2 or 3 arguments"),
            }
        }
    };
    workspace::update(&hc, &[op]).await.map_err(anyhow::Error::msg)?;
    println!("ok");
    Ok(())
}

fn find_ws(p: &workspace::Project, name: &str) -> Result<String> {
    p.workspace_by_name(name)
        .map(|w| w.id.clone())
        .ok_or_else(|| anyhow::anyhow!("project \"{}\" has no workspace named \"{name}\"", p.name))
}
