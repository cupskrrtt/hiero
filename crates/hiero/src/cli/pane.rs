use crate::{paths, workspace, ws_app, ws_tui};
use anyhow::Result;
use clap::Subcommand;
use hc_client::Client;

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum PaneDir {
    /// Side by side.
    Right,
    /// Stacked.
    Down,
}

#[derive(Subcommand)]
pub enum PaneCmd {
    /// Open a pane next to another one and print its id. A command after `--` runs in it.
    Split {
        /// The pane to split (default: $HIERO_PANE).
        #[arg(long)]
        pane: Option<String>,
        #[arg(long, value_enum, default_value = "right")]
        dir: PaneDir,
        /// The new pane's share of the split, in percent.
        #[arg(long, value_parser = clap::value_parser!(u16).range(1..=90))]
        size: Option<u16>,
        /// Name the pane.
        #[arg(long)]
        name: Option<String>,
        /// Keep the focus where it is.
        #[arg(long)]
        no_focus: bool,
        /// Run the command in the existing pane of this name (in the same workspace) instead of splitting.
        #[arg(long, requires = "name")]
        reuse: bool,
        /// The program and its arguments (default: a shell).
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Print a file and what is added to it, like `tail -F` (also on Windows):
    /// it waits for the file to appear and starts over when it is truncated.
    Follow { file: std::path::PathBuf },
    /// Close panes and end their programs.
    #[command(group(clap::ArgGroup::new("which").required(true).multiple(true)))]
    Close {
        /// Pane ids.
        #[arg(group = "which")]
        ids: Vec<String>,
        /// Panes with this name in the workspace of $HIERO_PANE (or $HIERO_WS); repeatable.
        #[arg(long = "name", group = "which")]
        names: Vec<String>,
        /// Skip names no pane has instead of failing.
        #[arg(long)]
        missing_ok: bool,
    },
    /// Take every other pane out of a pane's tab; their programs keep running.
    /// A layout saved before (`hiero pane layout`) brings them back, and so
    /// does closing this pane.
    HideOthers {
        /// The pane that stays (default: $HIERO_PANE).
        #[arg(long)]
        pane: Option<String>,
    },
    /// Put a tab's hidden panes back, beside what is there.
    Unhide {
        /// A pane of the tab (default: $HIERO_PANE).
        #[arg(long)]
        pane: Option<String>,
        /// Only when this pane is the one that hid them.
        #[arg(long)]
        mine: bool,
    },
    /// Print the layout of a pane's tab as JSON, or put one back with --restore
    /// (only when the tab still has exactly those panes; otherwise it is kept).
    Layout {
        /// A pane of the tab (default: $HIERO_PANE).
        #[arg(long)]
        pane: Option<String>,
        /// A layout printed earlier.
        #[arg(long)]
        restore: Option<String>,
    },
}

fn env_nonempty(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|s| !s.is_empty())
}

fn target_pane(pane: Option<String>) -> Result<String> {
    pane.or_else(|| env_nonempty(ws_app::ENV_PANE))
        .ok_or_else(|| anyhow::anyhow!("not inside a Hiero pane (no ${}): pass --pane ID", ws_app::ENV_PANE))
}

/// Sort and deduplicate `items`, keeping `last` (if present) at the very end.
fn sort_dedup_last(items: &mut Vec<String>, last: Option<&str>) {
    items.sort_by(|a, b| (last == Some(a.as_str())).cmp(&(last == Some(b.as_str()))).then_with(|| a.cmp(b)));
    items.dedup();
}

/// `hiero pane split` and `close`: edit the document; the open UI starts and drops the terminals.
pub async fn run(cmd: PaneCmd) -> Result<()> {
    use workspace::{Dir, SplitRequest, WsOp, new_id};
    if let PaneCmd::Follow { file } = &cmd {
        return follow(file);
    }
    let hc = Client::connect().await?;
    let doc = workspace::load(&hc).await.map_err(anyhow::Error::msg)?;
    match cmd {
        PaneCmd::Split { pane, dir, size, name, no_focus, reuse, command } => {
            let own = env_nonempty(ws_app::ENV_PANE);
            let target = target_pane(pane)?;
            let req = SplitRequest {
                dir: match dir {
                    PaneDir::Right => Dir::Horizontal,
                    PaneDir::Down => Dir::Vertical,
                },
                size,
                name,
                command: (!command.is_empty()).then(|| paths::shell_join(&command)),
                no_focus,
                reuse,
            };
            let new_pane_id = new_id("n");
            let (_, (id, old)) = workspace::update_with(&hc, |doc| {
                let (ops, id, old) = workspace::plan_split(doc, &target, &new_pane_id, &req)?;
                if old.is_some() && own.as_deref() == Some(id.as_str()) {
                    return Err("can't reuse the pane this runs in".into());
                }
                for op in &ops {
                    workspace::apply(doc, op)?;
                }
                Ok((id, old))
            })
            .await
            .map_err(anyhow::Error::msg)?;
            if let Some(addr) = old {
                ws_tui::kill_and_remove(&hc, &addr).await;
            }
            println!("{id}");
        }
        PaneCmd::Follow { .. } => unreachable!("handled above"),
        PaneCmd::Close { ids, names, missing_ok } => {
            let mut ids = ids;
            if !names.is_empty() {
                let ws = env_nonempty(ws_app::ENV_PANE)
                    .and_then(|p| doc.pane(&p).map(|(w, ..)| w.id.clone()))
                    .or_else(|| env_nonempty(ws_app::ENV_WS))
                    .ok_or_else(|| anyhow::anyhow!("not inside a Hiero pane (no ${}): close by id", ws_app::ENV_PANE))?;
                let (_, w) = doc.workspace(&ws).ok_or_else(|| anyhow::anyhow!("no workspace {ws}"))?;
                for name in &names {
                    match w.pane_by_name(name) {
                        Some(p) => ids.push(p.id.clone()),
                        None if missing_ok => {}
                        None => anyhow::bail!("workspace \"{}\" has no pane named \"{name}\"", w.name),
                    }
                }
            }
            let own = env_nonempty(ws_app::ENV_PANE);
            let own_terminal = own.as_deref().and_then(|p| doc.pane(p)).and_then(|(_, _, p)| p.terminal.clone());
            // The pane this runs in last: closing it ends this process too.
            sort_dedup_last(&mut ids, own.as_deref());
            // The pane's terminal from the document, and any live one labelled
            // with the pane (in case the document never got to record it).
            let mut terms: Vec<String> = ids.iter().filter_map(|id| doc.pane(id).and_then(|(_, _, p)| p.terminal.clone())).collect();
            for id in &ids {
                let labels = hc_client::Labels::from([(ws_app::LABEL_PANE.to_string(), id.clone())]);
                if let Ok(list) = hc.list(false, &labels).await {
                    terms.extend(list.terminals.into_iter().map(|t| t.address));
                }
            }
            sort_dedup_last(&mut terms, own_terminal.as_deref());
            if !ids.is_empty() {
                let ops: Vec<WsOp> = ids.iter().map(|id| WsOp::ClosePane { pane: id.clone() }).collect();
                workspace::update(&hc, &ops).await.map_err(anyhow::Error::msg)?;
            }
            println!("ok");
            for addr in terms {
                ws_tui::kill_and_remove(&hc, &addr).await;
            }
        }
        PaneCmd::HideOthers { pane } => {
            let target = target_pane(pane)?;
            workspace::update(&hc, &[WsOp::HideOthers { pane: target }]).await.map_err(anyhow::Error::msg)?;
            println!("ok");
        }
        PaneCmd::Unhide { pane, mine } => {
            let target = target_pane(pane)?;
            let (_, tab, _) = doc.pane(&target).ok_or_else(|| anyhow::anyhow!("no pane {target}"))?;
            if tab.hidden.is_empty() || (mine && tab.hidden_by.as_deref() != Some(target.as_str())) {
                println!("nothing hidden");
            } else {
                workspace::update(&hc, &[WsOp::Unhide { tab: tab.id.clone() }]).await.map_err(anyhow::Error::msg)?;
                println!("ok");
            }
        }
        PaneCmd::Layout { pane, restore } => match restore {
            None => {
                let target = target_pane(pane)?;
                let (_, tab, _) = doc.pane(&target).ok_or_else(|| anyhow::anyhow!("no pane {target}"))?;
                println!("{}", serde_json::json!({ "tab": tab.id, "layout": tab.layout }));
            }
            Some(json) => restore_layout(&hc, &doc, &json).await?,
        },
    }
    Ok(())
}

/// The terminal address to check for a saved pane being restored: prefer the
/// live record in the tab's `hidden` list (which reflects background starts or
/// restarts after the layout was saved), falling back to the saved snapshot.
fn saved_pane_terminal<'a>(doc: &'a workspace::WsDoc, tab: &str, saved: &'a workspace::Pane) -> Option<&'a str> {
    doc.tab(tab)
        .and_then(|(_, t)| t.hidden.iter().find(|h| h.id == saved.id))
        .and_then(|h| h.terminal.as_deref())
        .or(saved.terminal.as_deref())
}

async fn restore_layout(hc: &Client, doc: &workspace::WsDoc, json: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Saved {
        tab: String,
        layout: workspace::Layout,
    }
    let saved: Saved = serde_json::from_str(json).map_err(|e| anyhow::anyhow!("not a saved layout: {e}"))?;
    // A hidden pane comes back only while its program still runs;
    // one you ended meanwhile stays gone.
    let mut layout = saved.layout;
    for p in layout.panes().into_iter().cloned().collect::<Vec<_>>() {
        if doc.pane(&p.id).is_some() {
            continue;
        }
        let live = match saved_pane_terminal(doc, &saved.tab, &p) {
            Some(addr) => hc.get(addr).await.is_ok_and(|t| t.state == hc_client::TerminalState::Live),
            None => false,
        };
        if !live {
            layout = workspace::without_pane(&layout, &p.id);
        }
    }
    // Panes added to the tab since go next to the saved layout, so
    // it comes back and nothing is lost: across its own direction
    // (a split of the same direction would merge and lose its sizes).
    let extra: Vec<workspace::Pane> = doc
        .tab(&saved.tab)
        .map(|(_, t)| t.layout.panes().into_iter().filter(|p| layout.find(&p.id).is_none()).cloned().collect())
        .unwrap_or_default();
    let added = extra.len();
    let layout = workspace::beside(layout, extra);
    workspace::update(hc, &[workspace::WsOp::SetLayout { tab: saved.tab, layout }])
        .await
        .map_err(anyhow::Error::msg)?;
    if added > 0 {
        println!("ok, {added} pane(s) added meanwhile kept beside it");
    } else {
        println!("ok");
    }
    Ok(())
}

/// `hiero pane follow`: poll the file, print what was added. Never returns on its own.
fn follow(path: &std::path::Path) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    #[cfg(windows)]
    let _ = crossterm::ansi_support::supports_ansi(); // turns on VT processing for the colours
    let mut out = std::io::stdout().lock();
    let (mut pos, mut pending, mut buf) = (0u64, Vec::new(), vec![0u8; 64 * 1024]);
    loop {
        // Opened anew each time: a short-lived handle never blocks the writer
        // (Windows) and a replaced file is picked up.
        match std::fs::File::open(path) {
            Ok(mut f) => {
                let len = f.metadata()?.len();
                if len < pos {
                    (pos, pending) = (0, Vec::new());
                    out.write_all(b"\x1b[2J\x1b[H")?;
                }
                if len > pos {
                    f.seek(SeekFrom::Start(pos))?;
                    loop {
                        let n = f.read(&mut buf)?;
                        if n == 0 {
                            break;
                        }
                        pos += n as u64;
                        pending.extend_from_slice(&buf[..n]);
                        write_utf8(&mut out, &mut pending)?;
                    }
                    out.flush()?;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(anyhow::anyhow!("{}: {e}", path.display())),
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Write the UTF-8 in `pending` (bad bytes as U+FFFD, which the Windows console
/// needs) and keep a character cut off at the end for the next read.
fn write_utf8(out: &mut impl std::io::Write, pending: &mut Vec<u8>) -> std::io::Result<()> {
    loop {
        match std::str::from_utf8(pending) {
            Ok(s) => {
                out.write_all(s.as_bytes())?;
                pending.clear();
                return Ok(());
            }
            Err(e) => {
                let good = e.valid_up_to();
                out.write_all(&pending[..good])?;
                match e.error_len() {
                    None => {
                        pending.drain(..good);
                        return Ok(());
                    }
                    Some(bad) => {
                        out.write_all("\u{FFFD}".as_bytes())?;
                        pending.drain(..good + bad);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{saved_pane_terminal, sort_dedup_last, write_utf8};
    use crate::workspace::{Dir, Pane, WsDoc, WsOp, apply};

    #[test]
    fn saved_pane_terminal_prefers_current_hidden_record() {
        let mut doc = WsDoc::default();
        apply(&mut doc, &WsOp::AddProject { id: "p1".into(), name: "p".into(), root: "/".into() }).unwrap();
        apply(&mut doc, &WsOp::AddWorkspace {
            project: "p1".into(), id: "w1".into(), name: "w".into(), folder: "/".into(),
            tab_id: "t1".into(), pane_id: "n1".into(),
        }).unwrap();
        apply(&mut doc, &WsOp::SplitPane { pane: "n1".into(), dir: Dir::Horizontal, new_id: "n2".into() }).unwrap();
        let saved_n2 = Pane::shell("n2"); // terminal was None when layout was saved
        apply(&mut doc, &WsOp::HideOthers { pane: "n1".into() }).unwrap();
        apply(&mut doc, &WsOp::SetTerminal { pane: "n2".into(), terminal: Some("t99".into()) }).unwrap();
        assert_eq!(saved_pane_terminal(&doc, "t1", &saved_n2), Some("t99"));
    }

    #[test]
    fn sort_dedup_last_removes_non_adjacent_duplicates_and_keeps_own_last() {
        let mut ids: Vec<String> = ["n2", "n1", "n3", "n2", "n1"].into_iter().map(String::from).collect();
        sort_dedup_last(&mut ids, Some("n1"));
        assert_eq!(ids, vec!["n2", "n3", "n1"]);
    }

    #[test]
    fn write_utf8_keeps_a_cut_character_and_replaces_bad_bytes() {
        let (mut out, mut pending) = (Vec::new(), "a─".as_bytes()[..3].to_vec());
        write_utf8(&mut out, &mut pending).unwrap();
        assert_eq!((out.as_slice(), pending.len()), (&b"a"[..], 2));
        pending.extend_from_slice(&"─".as_bytes()[2..]);
        pending.extend_from_slice(b"\xffb");
        write_utf8(&mut out, &mut pending).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "a─\u{FFFD}b");
        assert!(pending.is_empty());
    }
}
