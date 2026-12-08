//! The workspace model: projects hold named workspaces, a workspace holds
//! tabs, a tab holds a tree of split panes, and each pane is one hc terminal.
//!
//! Stored in its own herdr-core document `hiero-ws`. Every change
//! is a [`WsOp`] applied by the pure [`apply`], which keeps it easy to test;
//! [`update`] does the read-modify-write against the core.

use hc_client::{AgentState, Client, ErrorKind, TerminalSet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};

pub const DOC_NAME: &str = "hiero-ws";

/// Which way a split lays out its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dir {
    /// Side by side (a row): children share the width.
    Horizontal,
    /// One above the other (a column): children share the height.
    Vertical,
}

/// One terminal slot in a tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pane {
    pub id: String,
    /// A name the person gave it; `None` shows what it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What to run; `None` is the machine's shell. Kept so a missing
    /// terminal can be started again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Where to run it; `None` is the workspace folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The hc terminal last seen here (it may be gone by now).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// Keys a newer Hiero wrote, kept so this version's writes don't drop them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Pane {
    pub fn shell(id: &str) -> Pane {
        Pane { id: id.into(), name: None, command: None, cwd: None, terminal: None, extra: Map::new() }
    }
}

/// A pane, or a split of several layouts. In JSON a node carries
/// `"type": "pane"` or `"type": "split"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Layout {
    Pane(Pane),
    Split {
        dir: Dir,
        children: Vec<Layout>,
        /// Relative weights, one per child (a missing or zero weight counts as 1).
        #[serde(default)]
        sizes: Vec<u16>,
    },
}

impl Layout {
    /// Every pane, left to right, top to bottom.
    pub fn panes(&self) -> Vec<&Pane> {
        let mut out = Vec::new();
        self.collect_panes(&mut out);
        out
    }

    fn collect_panes<'a>(&'a self, out: &mut Vec<&'a Pane>) {
        match self {
            Layout::Pane(p) => out.push(p),
            Layout::Split { children, .. } => children.iter().for_each(|c| c.collect_panes(out)),
        }
    }

    pub fn find(&self, id: &str) -> Option<&Pane> {
        match self {
            Layout::Pane(p) => (p.id == id).then_some(p),
            Layout::Split { children, .. } => children.iter().find_map(|c| c.find(id)),
        }
    }

    pub(super) fn find_mut(&mut self, id: &str) -> Option<&mut Pane> {
        match self {
            Layout::Pane(p) => (p.id == id).then_some(p),
            Layout::Split { children, .. } => children.iter_mut().find_map(|c| c.find_mut(id)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tab {
    pub id: String,
    pub name: String,
    pub layout: Layout,
    /// Id of the pane that has the keyboard.
    #[serde(default)]
    pub focus: String,
    /// Panes taken off the screen by `hiero pane hide-others` (a debug
    /// session); their programs keep running. They come back with the saved
    /// layout, or by themselves when `hidden_by` closes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<Pane>,
    /// The pane that hid them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_by: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Tab {
    /// The panes on screen and the hidden ones.
    pub fn all_panes(&self) -> Vec<&Pane> {
        let mut v = self.layout.panes();
        v.extend(self.hidden.iter());
        v
    }
}

/// Metadata for a workspace backed by a git worktree Hiero created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    /// Canonical root of the parent git repository.
    pub repo: String,
    /// Branch checked out for this worktree.
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    /// Where new panes start.
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub tabs: Vec<Tab>,
    #[serde(default)]
    pub active_tab: usize,
    /// Present when Hiero created a git worktree for this workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<Worktree>,
    /// Custom per-workspace agent workflow (`None` uses the built-in plan -> code -> verify).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<crate::workflow::WorkflowSpec>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    /// Variables every terminal started in this project gets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The whole document. Unknown keys are kept as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WsDoc {
    /// In the order the user sorted them.
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
    /// The store's version of this copy (0: not from the store). Background
    /// loads finish in any order; the UI keeps the newest.
    #[serde(skip)]
    pub version: u64,
}

impl WsDoc {
    /// A document never written (`null`) is empty. One this version can't read
    /// is an error, never empty: writing an empty one back would erase it.
    pub fn from_value(v: &Value) -> Result<WsDoc, String> {
        if v.is_null() {
            return Ok(WsDoc::default());
        }
        WsDoc::deserialize(v).map_err(|e| format!("doc {DOC_NAME} unreadable (written by another Hiero version?): {e}"))
    }

    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn project_by_name(&self, name: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.name == name)
    }

    pub fn workspace(&self, id: &str) -> Option<(&Project, &Workspace)> {
        self.projects.iter().find_map(|p| p.workspaces.iter().find(|w| w.id == id).map(|w| (p, w)))
    }

    pub fn tab(&self, id: &str) -> Option<(&Workspace, &Tab)> {
        self.all_workspaces().find_map(|w| w.tabs.iter().find(|t| t.id == id).map(|t| (w, t)))
    }

    pub fn pane(&self, id: &str) -> Option<(&Workspace, &Tab, &Pane)> {
        self.all_workspaces().find_map(|w| {
            w.tabs.iter().find_map(|t| t.layout.find(id).map(|p| (w, t, p)))
        })
    }

    /// Find a pane anywhere in the document, including hidden panes.
    pub fn any_pane(&self, id: &str) -> Option<(&Workspace, &Tab, &Pane)> {
        self.all_workspaces().find_map(|w| {
            w.tabs.iter().find_map(|t| {
                t.layout
                    .find(id)
                    .or_else(|| t.hidden.iter().find(|p| p.id == id))
                    .map(|p| (w, t, p))
            })
        })
    }

    /// Whether some workspace still has this pane, on screen or hidden.
    pub fn has_pane(&self, id: &str) -> bool {
        self.all_workspaces().any(|w| w.all_panes().iter().any(|p| p.id == id))
    }

    fn all_workspaces(&self) -> impl Iterator<Item = &Workspace> {
        self.projects.iter().flat_map(|p| p.workspaces.iter())
    }

    /// Whether any project, workspace, tab or pane already uses this id.
    pub(super) fn id_taken(&self, id: &str) -> bool {
        self.projects.iter().any(|p| {
            p.id == id
                || p.workspaces.iter().any(|w| {
                    w.id == id || w.tabs.iter().any(|t| t.id == id || t.all_panes().iter().any(|p| p.id == id))
                })
        })
    }
}

/// The text a person edits: one `KEY=VALUE` per line, sorted by key.
pub fn env_text(env: &BTreeMap<String, String>) -> String {
    env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n")
}

/// Read that text back. Blank lines and `#` lines are skipped; the value is
/// everything after the first `=`; a key given twice keeps its last value.
pub fn parse_env(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut env = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {n}: expected KEY=VALUE"));
        };
        let key = key.trim();
        let mut chars = key.chars();
        let ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ok {
            return Err(format!("line {n}: bad name \"{key}\" (letters, digits and _, not starting with a digit)"));
        }
        env.insert(key.to_string(), value.to_string());
    }
    Ok(env)
}

impl Project {
    pub fn workspace_by_name(&self, name: &str) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.name == name)
    }
}

impl Workspace {
    /// Every pane in every tab.
    pub fn panes(&self) -> Vec<&Pane> {
        self.tabs.iter().flat_map(|t| t.layout.panes()).collect()
    }

    /// Every pane, hidden ones too.
    pub fn all_panes(&self) -> Vec<&Pane> {
        self.tabs.iter().flat_map(|t| t.all_panes()).collect()
    }

    /// The first pane (in any tab) with this name.
    pub fn pane_by_name(&self, name: &str) -> Option<&Pane> {
        self.panes().into_iter().find(|p| p.name.as_deref() == Some(name))
    }
}

/// What the sidebar shows for a workspace: the most pressing state among its
/// terminals. Later variants win.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WsStatus {
    /// No pane has a terminal (or none that reports).
    None,
    Idle,
    Done,
    Working,
    /// Blocked or failed: needs you.
    Attention,
}

pub fn pane_status(p: &Pane, set: &TerminalSet) -> WsStatus {
    let Some(t) = p.terminal.as_ref().and_then(|a| set.terminals.get(a)) else {
        return WsStatus::None;
    };
    match t.agent_state() {
        AgentState::Blocked | AgentState::Error => WsStatus::Attention,
        AgentState::Working => WsStatus::Working,
        AgentState::Done => WsStatus::Done,
        AgentState::Idle => WsStatus::Idle,
        AgentState::Unknown => WsStatus::None,
    }
}

pub fn tab_status(t: &Tab, set: &TerminalSet) -> WsStatus {
    t.layout.panes().into_iter().map(|p| pane_status(p, set)).max().unwrap_or(WsStatus::None)
}

pub fn workspace_status(w: &Workspace, set: &TerminalSet) -> WsStatus {
    w.panes().into_iter().map(|p| pane_status(p, set)).max().unwrap_or(WsStatus::None)
}

/// A project shows the worst of its workspaces (for when it is collapsed).
pub fn project_status(p: &Project, set: &TerminalSet) -> WsStatus {
    p.workspaces.iter().map(|w| workspace_status(w, set)).max().unwrap_or(WsStatus::None)
}

/// Read-modify-write with retries when another writer got there first. The
/// closure runs against each freshly loaded document so planned ops stay valid.
pub async fn update_with<T>(
    c: &Client,
    mut f: impl FnMut(&mut WsDoc) -> Result<T, String>,
) -> Result<(WsDoc, T), String> {
    // Several writers at once is normal (a debug session opens many panes
    // while the UI records their terminals): retry, spread out a little.
    for attempt in 0..30u64 {
        if attempt > 0 {
            let jitter = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as u64 % 20);
            tokio::time::sleep(std::time::Duration::from_millis(5 + attempt.min(10) * 5 + jitter)).await;
        }
        let cur = c.doc_get(DOC_NAME).await.map_err(|e| e.to_string())?;
        let mut doc = WsDoc::from_value(&cur.value)?;
        let out = f(&mut doc)?;
        let value = serde_json::to_value(&doc).map_err(|e| e.to_string())?;
        match c.doc_set(DOC_NAME, &value, cur.version).await {
            Ok(set) => return Ok((WsDoc { version: set.version, ..doc }, out)),
            Err(e) if e.is_kind(ErrorKind::Conflict) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("the workspace list kept changing underneath; try again".into())
}

/// Read-modify-write with retries when another writer got there first. If an
/// op is refused nothing is written.
pub async fn update(c: &Client, ops: &[WsOp]) -> Result<WsDoc, String> {
    update_with(c, |doc| ops.iter().try_for_each(|op| apply(doc, op)))
        .await
        .map(|(doc, ())| doc)
}

pub async fn load(c: &Client) -> Result<WsDoc, String> {
    let cur = c.doc_get(DOC_NAME).await.map_err(|e| e.to_string())?;
    Ok(WsDoc { version: cur.version, ..WsDoc::from_value(&cur.value)? })
}

/// A short unique id such as `w-1a2b3c4d`. The caller makes ids so that
/// [`apply`] stays deterministic.
pub fn new_id(prefix: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 ^ d.as_secs() << 20)
        .unwrap_or(0) as u32;
    let n = N.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{:08x}", nanos.wrapping_mul(2_654_435_761).wrapping_add(n.wrapping_mul(0x9e37_79b1)))
}

/// The tree as text, for `hiero ws list`.
pub fn render_tree(doc: &WsDoc) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for p in &doc.projects {
        let mark = if p.collapsed { " (collapsed)" } else { "" };
        let _ = writeln!(s, "{}  {}{mark}", p.name, p.root);
        for w in &p.workspaces {
            let _ = writeln!(s, "  {}  {}", w.name, w.folder);
            for (i, t) in w.tabs.iter().enumerate() {
                let active = if i == w.active_tab { " *" } else { "" };
                let _ = writeln!(s, "    tab {}{active}", t.name);
                render_layout(&t.layout, &t.focus, 3, &mut s);
            }
        }
    }
    if s.is_empty() {
        s.push_str("no projects yet (hiero ws add-project <name>)\n");
    }
    s
}

fn render_layout(l: &Layout, focus: &str, depth: usize, s: &mut String) {
    use std::fmt::Write;
    let pad = "  ".repeat(depth);
    match l {
        Layout::Pane(p) => {
            let cmd = p.command.as_deref().unwrap_or("shell");
            let term = p.terminal.as_deref().unwrap_or("-");
            let f = if p.id == focus { " *" } else { "" };
            let name = p.name.as_deref().map(|n| format!("\"{n}\"  ")).unwrap_or_default();
            let _ = writeln!(s, "{pad}pane {}  {name}{cmd}  terminal {term}{f}", p.id);
        }
        Layout::Split { dir, children, sizes } => {
            let name = if *dir == Dir::Horizontal { "horizontal" } else { "vertical" };
            let w: Vec<String> = sizes.iter().map(|x| x.to_string()).collect();
            let _ = writeln!(s, "{pad}split {name} [{}]", w.join(":"));
            for c in children {
                render_layout(c, focus, depth + 1, s);
            }
        }
    }
}

mod layout;
mod ops;

pub use layout::{Border, borders, drag_sizes, rects, without_pane};
pub use ops::{Move, SplitRequest, WsOp, apply, beside, cwd_ops, plan_split};

#[cfg(test)]
mod tests;
