//! Document operations (`WsOp`), validation, and split planning.

use super::layout::{normalize, remove_pane, resize, split};
use super::{Dir, Layout, Pane, Project, Tab, Workspace, Worktree, WsDoc};
use hc_client::TerminalSet;
use std::collections::BTreeMap;

/// Up or down in the sidebar order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
}

/// One change to the document. Everything is addressed by id.
#[derive(Debug, Clone, PartialEq)]
pub enum WsOp {
    AddProject { id: String, name: String, root: String },
    RenameProject { id: String, name: String },
    /// Replaces the project's environment variables wholesale.
    SetProjectEnv { id: String, env: BTreeMap<String, String> },
    DeleteProject { id: String },
    MoveProject { id: String, dir: Move },
    SetCollapsed { id: String, collapsed: bool },
    /// A new workspace starts with one tab holding one shell pane.
    AddWorkspace { project: String, id: String, name: String, folder: String, tab_id: String, pane_id: String },
    RenameWorkspace { id: String, name: String },
    DeleteWorkspace { id: String },
    /// Moves within its project.
    MoveWorkspace { id: String, dir: Move },
    /// Attach or clear git worktree metadata on a workspace.
    SetWorktree { id: String, worktree: Option<Worktree> },
    /// Set or reset (`None`) a workspace's custom workflow definition.
    SetWorkflow { id: String, workflow: Option<crate::workflow::WorkflowSpec> },
    /// A new tab with one shell pane; it becomes the active tab.
    AddTab { workspace: String, id: String, name: String, pane_id: String },
    /// Refused for the last tab: a workspace always has one.
    CloseTab { id: String },
    RenameTab { id: String, name: String },
    SetActiveTab { workspace: String, index: usize },
    /// A new shell pane next to `pane`, in the same folder, and it gets the focus.
    SplitPane { pane: String, dir: Dir, new_id: String },
    /// Closing the last pane of a tab closes the tab (refused for the last tab).
    ClosePane { pane: String },
    SetFocus { pane: String },
    /// Grow (`delta` > 0) or shrink the pane's share of the nearest split that
    /// lays out along `dir`. The neighbour gives or takes the difference; weights
    /// never drop below 1, and at the limit nothing changes.
    ResizePane { tab: String, pane: String, dir: Dir, delta: i16 },
    /// Set the weights of the split at `path` (child indices from the tab's
    /// root) in one go: a border dragged with the mouse. One non-zero weight
    /// per child (the drag keeps each at 5% or more, see `drag_sizes`).
    SetSizes { tab: String, path: Vec<usize>, sizes: Vec<u16> },
    /// What the pane runs, for when its terminal has to be started again.
    SetCommand { pane: String, command: Option<String> },
    /// Name a pane; `None` or blank brings back the automatic title.
    RenamePane { pane: String, name: Option<String> },
    SetTerminal { pane: String, terminal: Option<String> },
    /// Where the pane's program is now, so a restart opens there again; `None`
    /// is the workspace folder. A pane that is gone is skipped, not refused:
    /// this comes from a background sync that can lose a race with a close.
    SetCwd { pane: String, cwd: Option<String> },
    /// Put back a tab layout saved earlier (`hiero pane layout`). Refused when
    /// the tab has a pane the layout doesn't (one you added meanwhile). The
    /// panes keep what they have now (name, command, terminal); the
    /// arrangement and sizes come back, and so do panes that were taken out
    /// (`hiero pane hide-others`), as they were saved, if no tab has them now.
    SetLayout { tab: String, layout: Layout },
    /// Take every other pane of `pane`'s tab off the screen, into its hidden
    /// list; their programs keep running.
    HideOthers { pane: String },
    /// Put a tab's hidden panes back on the screen, beside what is there.
    Unhide { tab: String },
}

fn clean_name(what: &str, name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err(format!("the {what} name can't be empty"));
    }
    Ok(n.to_string())
}

fn fresh_id(doc: &WsDoc, id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("empty id".into());
    }
    if doc.id_taken(id) {
        return Err(format!("id {id} is already used"));
    }
    Ok(())
}

fn project_ix(doc: &WsDoc, id: &str) -> Result<usize, String> {
    doc.projects.iter().position(|p| p.id == id).ok_or_else(|| format!("no project with id {id}"))
}

fn ws_ix(doc: &WsDoc, id: &str) -> Result<(usize, usize), String> {
    doc.projects
        .iter()
        .enumerate()
        .find_map(|(i, p)| p.workspaces.iter().position(|w| w.id == id).map(|j| (i, j)))
        .ok_or_else(|| format!("no workspace with id {id}"))
}

fn tab_ix(doc: &WsDoc, id: &str) -> Result<(usize, usize, usize), String> {
    doc.projects
        .iter()
        .enumerate()
        .find_map(|(i, p)| {
            p.workspaces
                .iter()
                .enumerate()
                .find_map(|(j, w)| w.tabs.iter().position(|t| t.id == id).map(|k| (i, j, k)))
        })
        .ok_or_else(|| format!("no tab with id {id}"))
}

fn pane_tab_ix(doc: &WsDoc, pane: &str) -> Result<(usize, usize, usize), String> {
    doc.projects
        .iter()
        .enumerate()
        .find_map(|(i, p)| {
            p.workspaces.iter().enumerate().find_map(|(j, w)| {
                w.tabs.iter().position(|t| t.layout.find(pane).is_some()).map(|k| (i, j, k))
            })
        })
        .ok_or_else(|| format!("no pane with id {pane}"))
}

/// Swap with the neighbour; at either end nothing happens (so a repeated
/// key press or a retried write is harmless).
fn shift<T>(v: &mut [T], i: usize, dir: Move) {
    match dir {
        Move::Up if i > 0 => v.swap(i, i - 1),
        Move::Down if i + 1 < v.len() => v.swap(i, i + 1),
        _ => {}
    }
}

fn new_tab(id: &str, name: &str, pane_id: &str) -> Tab {
    Tab {
        id: id.into(),
        name: name.into(),
        layout: Layout::Pane(Pane::shell(pane_id)),
        focus: pane_id.into(),
        hidden: vec![],
        hidden_by: None,
        extra: Default::default(),
    }
}

pub fn apply(doc: &mut WsDoc, op: &WsOp) -> Result<(), String> {
    match op {
        WsOp::AddProject { id, name, root } => {
            fresh_id(doc, id)?;
            let name = clean_name("project", name)?;
            if doc.project_by_name(&name).is_some() {
                return Err(format!("a project named \"{name}\" already exists"));
            }
            doc.projects.push(Project {
                id: id.clone(),
                name,
                root: root.clone(),
                collapsed: false,
                workspaces: vec![],
                env: BTreeMap::new(),
                extra: Default::default(),
            });
        }
        WsOp::RenameProject { id, name } => {
            let i = project_ix(doc, id)?;
            let name = clean_name("project", name)?;
            if doc.projects.iter().any(|p| p.name == name && p.id != *id) {
                return Err(format!("a project named \"{name}\" already exists"));
            }
            doc.projects[i].name = name;
        }
        WsOp::SetProjectEnv { id, env } => {
            let i = project_ix(doc, id)?;
            doc.projects[i].env = env.clone();
        }
        WsOp::DeleteProject { id } => {
            let i = project_ix(doc, id)?;
            doc.projects.remove(i);
        }
        WsOp::MoveProject { id, dir } => {
            let i = project_ix(doc, id)?;
            shift(&mut doc.projects, i, *dir);
        }
        WsOp::SetCollapsed { id, collapsed } => {
            let i = project_ix(doc, id)?;
            doc.projects[i].collapsed = *collapsed;
        }
        WsOp::AddWorkspace { project, id, name, folder, tab_id, pane_id } => {
            let pi = project_ix(doc, project)?;
            let name = clean_name("workspace", name)?;
            if doc.projects[pi].workspace_by_name(&name).is_some() {
                return Err(format!(
                    "project \"{}\" already has a workspace named \"{name}\"",
                    doc.projects[pi].name
                ));
            }
            for (n, x) in [(1, id), (2, tab_id), (3, pane_id)] {
                fresh_id(doc, x)?;
                if [id, tab_id, pane_id].iter().take(n - 1).any(|y| *y == x) {
                    return Err(format!("id {x} is used twice"));
                }
            }
            doc.projects[pi].workspaces.push(Workspace {
                id: id.clone(),
                name,
                folder: folder.clone(),
                tabs: vec![new_tab(tab_id, "shell", pane_id)],
                active_tab: 0,
                worktree: None,
                workflow: None,
                extra: Default::default(),
            });
        }
        WsOp::RenameWorkspace { id, name } => {
            let (pi, wi) = ws_ix(doc, id)?;
            let name = clean_name("workspace", name)?;
            let p = &mut doc.projects[pi];
            if p.workspaces.iter().any(|w| w.name == name && w.id != *id) {
                return Err(format!("project \"{}\" already has a workspace named \"{name}\"", p.name));
            }
            p.workspaces[wi].name = name;
        }
        WsOp::DeleteWorkspace { id } => {
            let (pi, wi) = ws_ix(doc, id)?;
            doc.projects[pi].workspaces.remove(wi);
        }
        WsOp::MoveWorkspace { id, dir } => {
            let (pi, wi) = ws_ix(doc, id)?;
            shift(&mut doc.projects[pi].workspaces, wi, *dir);
        }
        WsOp::SetWorktree { id, worktree } => {
            let (pi, wi) = ws_ix(doc, id)?;
            doc.projects[pi].workspaces[wi].worktree = worktree.clone();
        }
        WsOp::SetWorkflow { id, workflow } => {
            if let Some(spec) = workflow {
                spec.validate()?;
            }
            let (pi, wi) = ws_ix(doc, id)?;
            doc.projects[pi].workspaces[wi].workflow = workflow.clone();
        }
        WsOp::AddTab { workspace, id, name, pane_id } => {
            let (pi, wi) = ws_ix(doc, workspace)?;
            let name = clean_name("tab", name)?;
            if doc.projects[pi].workspaces[wi].tabs.iter().any(|t| t.name == name) {
                return Err(format!("this workspace already has a tab named \"{name}\""));
            }
            fresh_id(doc, id)?;
            fresh_id(doc, pane_id)?;
            if id == pane_id {
                return Err(format!("id {id} is used twice"));
            }
            let w = &mut doc.projects[pi].workspaces[wi];
            w.tabs.push(new_tab(id, &name, pane_id));
            w.active_tab = w.tabs.len() - 1;
        }
        WsOp::CloseTab { id } => {
            let (pi, wi, ti) = tab_ix(doc, id)?;
            remove_tab(&mut doc.projects[pi].workspaces[wi], ti)?;
        }
        WsOp::RenameTab { id, name } => {
            let (pi, wi, ti) = tab_ix(doc, id)?;
            let name = clean_name("tab", name)?;
            let w = &mut doc.projects[pi].workspaces[wi];
            if w.tabs.iter().any(|t| t.name == name && t.id != *id) {
                return Err(format!("this workspace already has a tab named \"{name}\""));
            }
            w.tabs[ti].name = name;
        }
        WsOp::SetActiveTab { workspace, index } => {
            let (pi, wi) = ws_ix(doc, workspace)?;
            let w = &mut doc.projects[pi].workspaces[wi];
            if *index >= w.tabs.len() {
                return Err(format!("tab {index} doesn't exist; the workspace has {}", w.tabs.len()));
            }
            w.active_tab = *index;
        }
        WsOp::SplitPane { pane, dir, new_id } => {
            let (pi, wi, ti) = pane_tab_ix(doc, pane)?;
            fresh_id(doc, new_id)?;
            let w = &mut doc.projects[pi].workspaces[wi];
            let tab = &mut w.tabs[ti];
            let cwd = tab.layout.find(pane).and_then(|p| p.cwd.clone());
            let new = Pane { cwd, ..Pane::shell(new_id) };
            split(&mut tab.layout, pane, *dir, new);
            tab.focus = new_id.clone();
        }
        WsOp::ClosePane { pane } => {
            let (pi, wi, ti) = pane_tab_ix(doc, pane)?;
            let w = &mut doc.projects[pi].workspaces[wi];
            // The pane that hid the others goes: they come back first.
            if w.tabs[ti].hidden_by.as_deref() == Some(pane.as_str()) {
                unhide(&mut w.tabs[ti]);
            }
            if w.tabs[ti].layout.panes().len() == 1 {
                return remove_tab(w, ti);
            }
            let tab = &mut w.tabs[ti];
            let before: Vec<String> = tab.layout.panes().iter().map(|p| p.id.clone()).collect();
            remove_pane(&mut tab.layout, pane);
            normalize(&mut tab.layout);
            if tab.focus == *pane || tab.layout.find(&tab.focus).is_none() {
                // Hand the focus to whichever pane took the closed one's place.
                let at = before.iter().position(|p| p == pane).unwrap_or(0);
                let after = tab.layout.panes();
                tab.focus = after[at.min(after.len() - 1)].id.clone();
            }
        }
        WsOp::SetLayout { tab, layout } => {
            let (pi, wi, ti) = tab_ix(doc, tab)?;
            let now: Vec<String> = doc.projects[pi].workspaces[wi].tabs[ti].layout.panes().iter().map(|p| p.id.clone()).collect();
            let want: Vec<String> = layout.panes().iter().map(|p| p.id.clone()).collect();
            if now.iter().any(|id| !want.contains(id)) {
                return Err(format!("the panes of tab {tab} changed since its layout was saved"));
            }
            if let Some(id) = want.iter().find(|id| !now.contains(id) && doc.pane(id).is_some()) {
                return Err(format!("pane {id} is in another tab now"));
            }
            let t = &mut doc.projects[pi].workspaces[wi].tabs[ti];
            let mut new = layout.clone();
            refresh_panes(&mut new, &t.layout);
            // A pane coming back from the hidden list keeps what it has there.
            for h in &t.hidden {
                replace_pane(&mut new, h);
            }
            normalize(&mut new);
            t.layout = new;
            let layout = &t.layout;
            t.hidden.retain(|h| layout.find(&h.id).is_none());
            if t.hidden.is_empty() {
                t.hidden_by = None;
            }
            if t.layout.find(&t.focus).is_none() {
                t.focus = t.layout.panes()[0].id.clone();
            }
        }
        WsOp::HideOthers { pane } => {
            let (pi, wi, ti) = pane_tab_ix(doc, pane)?;
            let t = &mut doc.projects[pi].workspaces[wi].tabs[ti];
            let keep = t.layout.find(pane).cloned().ok_or_else(|| format!("no pane {pane}"))?;
            let others: Vec<Pane> = t.layout.panes().into_iter().filter(|p| p.id != *pane).cloned().collect();
            t.hidden.extend(others);
            t.hidden_by = Some(pane.clone());
            t.layout = Layout::Pane(keep);
            t.focus = pane.clone();
        }
        WsOp::Unhide { tab } => {
            let (pi, wi, ti) = tab_ix(doc, tab)?;
            unhide(&mut doc.projects[pi].workspaces[wi].tabs[ti]);
        }
        WsOp::SetFocus { pane } => {
            let (pi, wi, ti) = pane_tab_ix(doc, pane)?;
            doc.projects[pi].workspaces[wi].tabs[ti].focus = pane.clone();
        }
        WsOp::ResizePane { tab, pane, dir, delta } => {
            let (pi, wi, ti) = tab_ix(doc, tab)?;
            let layout = &mut doc.projects[pi].workspaces[wi].tabs[ti].layout;
            if layout.find(pane).is_none() {
                return Err(format!("pane {pane} is not in tab {tab}"));
            }
            resize(layout, pane, *dir, *delta as i32);
        }
        WsOp::SetSizes { tab, path, sizes: new } => {
            let (pi, wi, ti) = tab_ix(doc, tab)?;
            let mut l = &mut doc.projects[pi].workspaces[wi].tabs[ti].layout;
            for &i in path {
                l = match l {
                    Layout::Split { children, .. } if i < children.len() => &mut children[i],
                    _ => return Err(format!("no split at {path:?} in tab {tab}")),
                };
            }
            let Layout::Split { children, sizes, .. } = l else { return Err(format!("no split at {path:?} in tab {tab}")) };
            if new.len() != children.len() {
                return Err(format!("the split has {} children, not {}", children.len(), new.len()));
            }
            if new.contains(&0) {
                return Err("a pane can't have no share of the split".into());
            }
            *sizes = new.clone();
        }
        WsOp::RenamePane { pane, name } => {
            let (pi, wi, ti) = pane_tab_ix(doc, pane)?;
            let name = name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
            if let Some(p) = doc.projects[pi].workspaces[wi].tabs[ti].layout.find_mut(pane) {
                p.name = name;
            }
        }
        WsOp::SetCommand { pane, command } => {
            let (pi, wi, ti) = pane_tab_ix(doc, pane)?;
            if let Some(p) = doc.projects[pi].workspaces[wi].tabs[ti].layout.find_mut(pane) {
                p.command = command.clone();
            }
        }
        WsOp::SetTerminal { pane, terminal } => {
            let found = doc
                .projects
                .iter_mut()
                .flat_map(|p| p.workspaces.iter_mut())
                .flat_map(|w| w.tabs.iter_mut())
                .find_map(|t| t.layout.find_mut(pane).or_else(|| t.hidden.iter_mut().find(|p| &p.id == pane)));
            let p = found.ok_or_else(|| format!("no pane with id {pane}"))?;
            p.terminal = terminal.clone();
        }
        WsOp::SetCwd { pane, cwd } => {
            let tabs = doc.projects.iter_mut().flat_map(|p| p.workspaces.iter_mut()).flat_map(|w| w.tabs.iter_mut());
            for t in tabs {
                if let Some(p) = t.layout.find_mut(pane).or_else(|| t.hidden.iter_mut().find(|p| &p.id == pane)) {
                    p.cwd = cwd.clone();
                    break;
                }
            }
        }
    }
    Ok(())
}

/// One `SetCwd` per shell pane whose shell, back at its prompt, sits somewhere
/// other than the folder the document has for it, so a restarted core starts
/// the pane where it was left. Only the shell itself counts (the foreground
/// process is the terminal's own): while a program runs in front, or `:cd`s
/// inside nvim, the folder stays where the shell was. Panes started with a
/// command keep the folder they started in. Remote terminals (`machine/t7`)
/// are skipped: their folders are on another machine.
pub fn cwd_ops(doc: &WsDoc, set: &TerminalSet) -> Vec<WsOp> {
    let mut ops = vec![];
    for w in doc.all_workspaces() {
        for p in w.all_panes().into_iter().filter(|p| p.command.is_none()) {
            let Some(addr) = p.terminal.as_deref().filter(|a| !a.contains('/')) else { continue };
            let Some(t) = set.get(addr).filter(|t| t.is_live()) else { continue };
            let Some(fg) = t.foreground.as_ref() else { continue };
            if t.pid.is_none() || u32::try_from(fg.pid).ok() != t.pid || fg.cwd.is_empty() {
                continue;
            }
            let now = fg.cwd.as_str();
            let cwd = (now != w.folder).then(|| now.to_string());
            if cwd != p.cwd {
                ops.push(WsOp::SetCwd { pane: p.id.clone(), cwd });
            }
        }
    }
    ops
}

/// A workspace never has zero tabs, so the last one can't go.
fn remove_tab(w: &mut Workspace, ti: usize) -> Result<(), String> {
    if w.tabs.len() == 1 {
        return Err(format!(
            "\"{}\" is the last tab of workspace \"{}\"; delete the workspace instead",
            w.tabs[0].name, w.name
        ));
    }
    w.tabs.remove(ti);
    if ti < w.active_tab {
        w.active_tab -= 1;
    }
    w.active_tab = w.active_tab.min(w.tabs.len() - 1);
    Ok(())
}

/// What `hiero pane split` asks for.
#[derive(Debug, Clone)]
pub struct SplitRequest {
    pub dir: Dir,
    /// The new pane's share (1..=90 percent) of the split it lands in.
    pub size: Option<u16>,
    pub name: Option<String>,
    /// What to run (a shell line); `None` is a shell.
    pub command: Option<String>,
    /// Leave the focus where it was.
    pub no_focus: bool,
    /// With a name: reuse the pane of that name in the workspace instead of splitting.
    pub reuse: bool,
}

/// The ops for `hiero pane split` next to `target`, the id of the pane they
/// leave running the command, and the terminal of a reused pane that must
/// be ended. Nothing is applied; the ops are checked against a copy.
pub fn plan_split(doc: &WsDoc, target: &str, new_id: &str, r: &SplitRequest) -> Result<(Vec<WsOp>, String, Option<String>), String> {
    let (ws, tab, _) = doc.pane(target).ok_or_else(|| format!("no pane {target}"))?;
    let name = match r.name.as_deref().map(str::trim) {
        Some("") => return Err("the name can't be empty".into()),
        n => n,
    };
    if r.reuse && name.is_none() {
        return Err("--reuse needs --name".into());
    }
    if r.size.is_some_and(|s| !(1..=90).contains(&s)) {
        return Err("--size must be between 1 and 90".into());
    }
    let set_command = |pane: &str| WsOp::SetCommand { pane: pane.to_string(), command: r.command.clone() };
    if let Some(old) = name.filter(|_| r.reuse).and_then(|n| ws.pane_by_name(n)) {
        // The restore rule starts the pane again once it has no terminal.
        let ops = vec![set_command(&old.id), WsOp::SetTerminal { pane: old.id.clone(), terminal: None }];
        return Ok((ops, old.id.clone(), old.terminal.clone()));
    }
    let mut ops = vec![WsOp::SplitPane { pane: target.to_string(), dir: r.dir, new_id: new_id.to_string() }];
    if r.command.is_some() {
        ops.push(set_command(new_id));
    }
    if let Some(n) = name {
        ops.push(WsOp::RenamePane { pane: new_id.to_string(), name: Some(n.to_string()) });
    }
    let mut scratch = doc.clone();
    apply(&mut scratch, &ops[0])?;
    if let Some(pct) = r.size {
        let (_, t, _) = scratch.pane(new_id).ok_or("the split lost the new pane")?;
        if let Some((path, i, sizes)) = parent_split(&t.layout, new_id, &mut vec![]) {
            ops.push(WsOp::SetSizes { tab: t.id.clone(), path, sizes: share_for(&sizes, i, pct) });
        }
    }
    if r.no_focus && !tab.focus.is_empty() {
        ops.push(WsOp::SetFocus { pane: tab.focus.clone() });
    }
    ops[1..].iter().try_for_each(|op| apply(&mut scratch, op))?;
    Ok((ops, new_id.to_string(), None))
}

/// The split directly above pane `id`: its path from the root, the pane's
/// index in it, and the weights (one per child, a missing or zero one as 1).
fn parent_split(l: &Layout, id: &str, path: &mut Vec<usize>) -> Option<(Vec<usize>, usize, Vec<u16>)> {
    let Layout::Split { children, sizes, .. } = l else { return None };
    if let Some(i) = children.iter().position(|c| matches!(c, Layout::Pane(p) if p.id == id)) {
        let w = (0..children.len()).map(|k| sizes.get(k).copied().filter(|&x| x > 0).unwrap_or(1)).collect();
        return Some((path.clone(), i, w));
    }
    for (k, c) in children.iter().enumerate() {
        path.push(k);
        if let Some(found) = parent_split(c, id, path) {
            return Some(found);
        }
        path.pop();
    }
    None
}

/// Weights where child `i` gets `pct` percent and the others keep their proportions.
pub(super) fn share_for(weights: &[u16], i: usize, pct: u16) -> Vec<u16> {
    fn gcd(a: u64, b: u64) -> u64 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let others: u64 = weights.iter().enumerate().filter(|&(k, _)| k != i).map(|(_, &w)| w as u64).sum();
    let pct = pct as u64;
    // The others scale by (100 - pct), the new one is `others * pct`.
    let mut v: Vec<u64> =
        weights.iter().enumerate().map(|(k, &w)| if k == i { others * pct } else { w as u64 * (100 - pct) }).collect();
    let g = v.iter().fold(0, |g, &x| gcd(g, x)).max(1);
    v.iter_mut().for_each(|x| *x /= g);
    let big = v.iter().copied().max().unwrap_or(1);
    let cap = u16::MAX as u64;
    v.into_iter().map(|x| (if big > cap { x * cap / big } else { x }).max(1) as u16).collect()
}

/// Put `p` in place of the pane with its id in `l`, if there is one.
fn replace_pane(l: &mut Layout, p: &Pane) {
    match l {
        Layout::Pane(q) if q.id == p.id => *q = p.clone(),
        Layout::Pane(_) => {}
        Layout::Split { children, .. } => children.iter_mut().for_each(|c| replace_pane(c, p)),
    }
}

/// Bring a tab's hidden panes back, beside its layout.
fn unhide(t: &mut Tab) {
    t.hidden_by = None;
    let layout = std::mem::replace(&mut t.layout, Layout::Pane(Pane::shell("")));
    t.layout = beside(layout, std::mem::take(&mut t.hidden));
    normalize(&mut t.layout);
}

/// `panes` next to `layout`: across the direction of its top split (one of the
/// same direction would merge and lose its sizes), the layout keeping the larger share.
pub fn beside(layout: Layout, panes: Vec<Pane>) -> Layout {
    if panes.is_empty() {
        return layout;
    }
    let dir = match &layout {
        Layout::Split { dir: Dir::Horizontal, .. } => Dir::Vertical,
        _ => Dir::Horizontal,
    };
    let mut sizes = vec![3 * panes.len() as u16];
    sizes.extend(std::iter::repeat_n(1, panes.len()));
    let mut children = vec![layout];
    children.extend(panes.into_iter().map(Layout::Pane));
    Layout::Split { dir, children, sizes }
}

/// Replace every pane in `l` with the pane of the same id in `from`.
fn refresh_panes(l: &mut Layout, from: &Layout) {
    match l {
        Layout::Pane(p) => {
            if let Some(now) = from.find(&p.id) {
                *p = now.clone();
            }
        }
        Layout::Split { children, .. } => children.iter_mut().for_each(|c| refresh_panes(c, from)),
    }
}
