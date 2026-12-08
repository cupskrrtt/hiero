//! State and key handling of the workspace screen: the sidebar, the prefix
//! key, dialogs, and which terminal the pane shows. No I/O here: the event
//! loop (`ws_tui`) carries out the [`Action`]s this asks for, so all of it
//! can be tested.

use crate::copy::{Copy, Step};
use crate::notify::Alert;
use crate::paths::{self, expand_home};
use crate::widgets::{PaneView, TextInput};
use crate::config::Prefix;
use crate::keys::{self, MouseAct};
use crate::workspace::{self, Border, Dir, Move, Tab, Workspace, WsDoc, WsOp, WsStatus, new_id};
use crate::ws_ui;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use hc_client::{AgentState, EventData, RunParams, Status, Terminal, TerminalSet, WatchMsg};
use ratatui::layout::Rect;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

pub const LABEL_WS: &str = "hiero.ws";
/// How long a program may run without its pane before it is ended.
const ORPHAN_AFTER: Duration = Duration::from_secs(5);
pub const LABEL_PANE: &str = "hiero.pane";
/// Set in every pane's environment, so a `hiero` started inside a pane can
/// tell it would be nesting.
pub const ENV_PANE: &str = "HIERO_PANE";
pub const ENV_WS: &str = "HIERO_WS";
pub const LABEL_PROJECT: &str = "hiero.project";

/// How much one `H` `J` `K` `L` press moves a border, in percent of the split.
const RESIZE_STEP: i16 = 5;

/// Arrow keys sent for one wheel notch to a full-screen program that doesn't take the mouse.
const WHEEL_LINES: usize = 3;

/// X10 mode (`?9`) reports presses only, without modifiers.
fn mods_for(s: &vt100::Screen, mods: KeyModifiers) -> KeyModifiers {
    if s.mouse_protocol_mode() == vt100::MouseProtocolMode::Press { KeyModifiers::NONE } else { mods }
}

/// How many columns `<` `>` move the sidebar edge.
const SIDEBAR_STEP: u16 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Workspace,
    Sidebar,
}

/// One visible line of the sidebar, by id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Project(String),
    Workspace(String),
}

impl Row {
    pub fn id(&self) -> &str {
        match self {
            Row::Project(id) | Row::Workspace(id) => id,
        }
    }
}

/// How to fill the pane of a workspace.
#[derive(Debug, Clone)]
pub enum Plan {
    /// The pane's terminal is still running: attach to it.
    Attach { pane: String, addr: String },
    /// There is none (never started, or gone): start one, then record it.
    Start { pane: String, params: RunParams },
    /// Its program ended on its own: show that, and start nothing.
    Ended { pane: String, addr: String, why: String },
}

impl Plan {
    pub fn pane(&self) -> &str {
        match self {
            Plan::Attach { pane, .. } | Plan::Start { pane, .. } | Plan::Ended { pane, .. } => pane,
        }
    }
}

/// Work for the event loop. (Short-lived and few, so the size gap is fine.)
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Action {
    LoadDoc,
    Update(Vec<WsOp>),
    /// Apply document ops and, only if the write succeeds, kill and remove these terminals.
    UpdateThenKill { ops: Vec<WsOp>, kill: Vec<String> },
    /// Create a git worktree off the UI thread, then add the workspace (rolling back the worktree if doc update fails).
    CreateWorktreeWorkspace {
        repo: String,
        folder: String,
        branch: String,
        ops: Vec<WsOp>,
    },
    /// Verify a worktree is clean & merged, kill terminals, delete workspace, then remove the worktree and branch.
    DeleteWorktreeWorkspace {
        ops: Vec<WsOp>,
        kill: Vec<String>,
        repo: String,
        folder: String,
        branch: String,
    },
    /// Close the pane's attach stream (the program keeps running).
    Detach(String),
    /// Start or attach, then stream into a pane of this many inner cells.
    /// `attempt` tells a late answer from one for an older attempt.
    Open { plan: Plan, attempt: u64, cols: u16, rows: u16 },
    Resize { pane: String, cols: u16, rows: u16 },
    /// Tell the pane's program its size in-band (`CSI 48 ; rows ; cols ; 0 ; 0 t`),
    /// for a program that turned on mode 2048: neovim then ignores SIGWINCH and
    /// waits for this report, which the terminal (Hiero, here) has to send.
    SizeReport { pane: String, cols: u16, rows: u16 },
    /// Kill these terminals and remove them from hc.
    Kill(Vec<String>),
    /// Put this text on the system clipboard.
    Clipboard(String),
    /// Start a pane's terminal in the background (no attach) and record it.
    Start { pane: String, params: RunParams },
    /// Clear the outer terminal and repaint every cell from scratch.
    Redraw,
    /// Switch the active UI theme preset live (`None` restores `config.toml`).
    SetTheme(Option<String>),
    /// Read the recent screen + scrollback of a terminal for the Agent Inbox preview.
    ReadPreview { addr: String, lines: usize },
    /// Type a reply line into an agent terminal (`force` sends even while blocked).
    SendText { addr: String, text: String, force: bool },
    /// Send named keys (e.g. `["y", "enter"]`) to an agent terminal.
    SendKeys { addr: String, keys: Vec<String> },
    /// Interrupt an agent terminal via `terminal.interrupt`.
    Interrupt { addr: String },
    /// Load `hiero-workflows` from herdr-core.
    LoadWorkflows,
    /// Start a new workflow run for `workspace` (optionally reusing the focused pane's terminal).
    WorkflowStart {
        workspace: String,
        task: String,
        spec: crate::workflow::WorkflowSpec,
        /// `(tab_id, pane_id, terminal_addr)` of the workspace's currently focused live pane, if any.
        reuse_pane: Option<(String, String, String)>,
    },
    /// Launch a workflow stage (initial, next, approved, or retried).
    WorkflowAdvance { workspace: String, stage: usize, retry: bool, failed_terminal: Option<String> },
    /// Update workflow run status (paused for approval, done, or failed).
    WorkflowSetStatus {
        workspace: String,
        status: crate::workflow::RunStatus,
        note: String,
        next_stage: Option<usize>,
    },
    /// Stop an active workflow run and end its current terminal.
    WorkflowStop { workspace: String, terminal: Option<String> },
}

/// What a pane's terminal needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fate {
    /// Still running.
    Running,
    /// Not there, or taken down by the system: start it again.
    Missing,
    /// Its program ended on its own or was killed: leave it, say why.
    Ended(String),
}

/// The restart rule. A terminal that is gone from hc, or that finished
/// because the system went down (a reboot, a core restart), comes back by
/// itself. One that exited or was killed was ended on purpose, so it stays
/// ended until the person asks.
pub fn fate(t: Option<&Terminal>) -> Fate {
    let Some(t) = t else { return Fate::Missing };
    if t.is_live() {
        return Fate::Running;
    }
    match t.reason.as_deref() {
        Some("server_stop" | "host_shutdown" | "holder_lost" | "stopped_by_restart") => Fate::Missing,
        reason => {
            let why = reason.unwrap_or("ended").replace('_', " ");
            Fate::Ended(match t.exit_code {
                Some(code) => format!("{why} (code {code})"),
                None => why,
            })
        }
    }
}

/// How to fill one pane. With `fresh` a new terminal is started even if the
/// old one still runs.
pub fn plan(doc: &WsDoc, set: &TerminalSet, ws_id: &str, pane_id: &str, fresh: bool) -> Option<Plan> {
    let (project, w) = doc.workspace(ws_id)?;
    let pane = w.all_panes().into_iter().find(|p| p.id == pane_id)?;
    if !fresh && let Some(addr) = &pane.terminal {
        match fate(set.get(addr)) {
            Fate::Running => return Some(Plan::Attach { pane: pane.id.clone(), addr: addr.clone() }),
            Fate::Ended(why) => return Some(Plan::Ended { pane: pane.id.clone(), addr: addr.clone(), why }),
            Fate::Missing => {}
        }
    }
    // The folder the pane was last in, unless it has been deleted since: then
    // the workspace folder, so the pane still starts.
    let cwd = pane.cwd.clone().filter(|c| std::path::Path::new(c).is_dir()).unwrap_or_else(|| w.folder.clone());
    let mut params = RunParams::new().cwd(cwd);
    if let Some(cmd) = &pane.command {
        params = params.line(cmd.clone());
    }
    params.labels.insert(LABEL_WS.into(), w.id.clone());
    params.labels.insert(LABEL_PANE.into(), pane.id.clone());
    params.labels.insert(LABEL_PROJECT.into(), project.name.clone());
    // Project variables first, so Hiero's own always win.
    params.env.extend(project.env.clone());
    params.env.insert(ENV_PANE.into(), pane.id.clone());
    params.env.insert(ENV_WS.into(), w.id.clone());
    Some(Plan::Start { pane: pane.id.clone(), params })
}

/// A direction for moving the focus between panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Left,
    Right,
    Up,
    Down,
}

/// The pane next to `from` in direction `nav`, by where the panes really are:
/// the nearest ones that overlap it along the other axis, the biggest overlap
/// first (the first one, top or left, on a tie).
pub fn neighbor(rects: &[(String, Rect)], from: &str, nav: Nav) -> Option<String> {
    let me = rects.iter().find(|(id, _)| id == from)?.1;
    let span = |r: Rect, vertical_axis: bool| -> (i32, i32) {
        if vertical_axis { (r.y as i32, r.y as i32 + r.height as i32) } else { (r.x as i32, r.x as i32 + r.width as i32) }
    };
    let (mut best, mut best_key) = (None, (i32::MAX, 0));
    for (id, r) in rects.iter().filter(|(id, _)| id != from) {
        // `gap` along the move axis; `lo..hi` overlap on the other.
        let (gap, (a0, a1), (b0, b1)) = match nav {
            Nav::Right => (r.x as i32 - (me.x as i32 + me.width as i32), span(me, true), span(*r, true)),
            Nav::Left => (me.x as i32 - (r.x as i32 + r.width as i32), span(me, true), span(*r, true)),
            Nav::Down => (r.y as i32 - (me.y as i32 + me.height as i32), span(me, false), span(*r, false)),
            Nav::Up => (me.y as i32 - (r.y as i32 + r.height as i32), span(me, false), span(*r, false)),
        };
        let overlap = a1.min(b1) - a0.max(b0);
        if gap < 0 || overlap <= 0 {
            continue;
        }
        let key = (gap, -overlap);
        if best.is_none() || key < best_key {
            best = Some(id.clone());
            best_key = key;
        }
    }
    best
}

// ---- dialogs ----------------------------------------------------------------

pub enum FormKind {
    AddProject,
    AddWorkspace {
        project: String,
        /// Canonical git repo root when the project is a git repo.
        git_root: Option<String>,
        /// Whether creating a git worktree is toggled on.
        worktree: bool,
        /// Keep auto-filling folder/branch from workspace name until edited manually.
        auto_folder: bool,
        auto_branch: bool,
    },
    Rename { id: String },
    RenameTab { id: String },
    RenamePane { pane: String },
    /// A new tab, asking what it runs first.
    NewTab { workspace: String },
    /// A split of `pane`, asking what the new pane runs first.
    NewSplit { pane: String, dir: Dir },
    /// The environment variables of a project, one `KEY=VALUE` per line.
    Env { project: String },
    /// Edit or add one stage of a workspace's workflow.
    WorkflowStage { workspace: String, index: Option<usize> },
    /// Ask for a task description before starting a workspace's workflow.
    WorkflowTask { workspace: String },
}

/// What a yes/no question is about.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfirmKind {
    Delete { id: String, worktree: Option<workspace::Worktree> },
    ClosePane(String),
    CloseTab(String),
    /// Restart these panes (their ids) so they get the project's new environment.
    RestartEnv(Vec<String>),
}

pub struct Field {
    pub label: &'static str,
    pub placeholder: &'static str,
    pub is_dir: bool,
    /// When `Some`, this row is a boolean toggle (`Space` flips it) rather than a text input.
    pub toggle: Option<bool>,
    pub input: TextInput,
}

pub struct Form {
    pub kind: FormKind,
    pub title: String,
    pub fields: Vec<Field>,
    pub focus: usize,
    pub error: Option<String>,
}

pub enum Dialog {
    /// The help text, scrolled by this many lines.
    Help(usize),
    Form(Form),
    Confirm { kind: ConfirmKind, message: String },
    /// Live theme preset picker.
    Theme { index: usize, previous: Option<String> },
    /// Global Agent Cockpit Inbox with live preview & quick-reply.
    Inbox(InboxState),
    /// Per-workspace customizable workflow editor and runner (`ctrl+b f`).
    Workflow(WorkflowModal),
}

/// What a key press means for the program in the pane.
#[derive(Debug, PartialEq)]
pub enum Out {
    Key(KeyEvent),
    /// Raw bytes (the prefix key typed twice).
    Bytes(Vec<u8>),
}

/// What is under a screen cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    /// A sidebar row (project or workspace id).
    Sidebar(String),
    /// A pane row in the sidebar's bottom `─ panes ─` drawer.
    SidebarPane(String),
    /// A tab of the tabs bar.
    Tab(usize),
    /// The top-right `◐ project › ws` attention pill in the tabs bar.
    AttentionPill,
    /// A pane. `cell` is pane-local (0-based, inside the border); `None` on
    /// the border or the title.
    Pane { id: String, cell: Option<(u16, u16)> },
    /// The line between two panes, for dragging.
    Border(Border),
    Nothing,
}

/// A mouse button held down, and where it started.
enum Drag {
    /// Started on a pane whose program takes mouse reports: the drag and the
    /// release go to it, wherever the pointer is.
    Pane(String),
    /// Selecting with the pointer in a pane in copy mode.
    Copy(String),
    /// A border being moved. The sizes are applied here as the pointer moves
    /// and sent to the document on release.
    Border { tab: String, border: Border, grab: i32, moved: Option<Vec<u16>> },
}

/// One pane: its stream's screen, or why it has none. The panes of the
/// active tab have one, and so does every pane that was shown before and
/// still runs: it stays attached while another tab or workspace is on
/// screen, because a terminal nobody is attached to goes back to the core's
/// own size (200x120), and what its program prints meanwhile is laid out for
/// that size, not for the pane.
#[derive(Default)]
pub struct Slot {
    pub attempt: u64,
    /// Present once attached.
    pub view: Option<PaneView>,
    pub error: Option<String>,
    /// Not started on purpose (`restore = false`): Enter starts it.
    pub idle: bool,
    /// Inner cells (cols, rows) the stream and the parser have.
    pub size: (u16, u16),
    /// The attach stream closed (as opposed to a pane that was never running).
    pub lost: bool,
    /// The pane was resized: take a fresh picture from the core at this time.
    resync_at: Option<Instant>,
    /// The attempt of a fresh attach under way; the view stays up meanwhile.
    resync: Option<u64>,
    /// The screen of that fresh attach, shown from its first output on.
    pending: Option<PaneView>,
    /// In the active tab at the last sync.
    shown: bool,
}

impl Slot {
    /// Attached to a program that still runs.
    fn live(&self) -> bool {
        !self.lost && self.view.as_ref().is_some_and(|v| v.ended.is_none())
    }
}

/// How long a pane's size has to hold still before its screen is taken
/// again from the core (a border drag resizes many times).
const RESYNC_DELAY: Duration = Duration::from_millis(150);

/// A short error in the bottom bar.
struct Flash {
    msg: String,
    error: bool,
    at: Instant,
}

pub struct WsApp {
    pub doc: WsDoc,
    pub set: TerminalSet,
    pub focus: Focus,
    /// The sidebar cursor: a project or workspace id.
    pub sel: String,
    pub prefix: Prefix,
    /// The prefix was pressed; the next key is a command.
    pub armed: bool,
    pub dialog: Option<Dialog>,
    /// The workspace shown in the pane area.
    pub open: Option<String>,
    /// The panes of the active tab that are open or opening, by pane id.
    pub slots: HashMap<String, Slot>,
    /// Panes whose terminal is being started right now (never start one twice).
    starting: HashSet<String>,
    /// Terminals started in this run, by pane: the terminal list may not
    /// know them yet, and they must not be started a second time.
    recent: HashMap<String, String>,
    /// Background starts that failed; they are not retried until the pane is opened.
    failed: HashSet<String>,
    /// Live programs labelled with a pane their workspace no longer has, and
    /// since when (see `sweep_orphans`).
    orphans: HashMap<String, Instant>,
    /// `[workspace] restore`: start missing terminals without being asked.
    pub auto_restore: bool,
    /// Lines of history per pane.
    pub scrollback: usize,
    next_attempt: u64,
    /// The tab (id) whose focused pane fills the area. View only, not saved.
    pub zoom: Option<String>,
    /// Copy mode, on the focused pane.
    pub copy: Option<Copy>,
    /// Where the panes go (below the tabs bar).
    pub panes_area: Rect,
    /// The whole screen, to lay the panes out again when the sidebar changes.
    screen: Rect,
    /// What the panes were last laid out for (screen, banner shown, sidebar columns).
    laid_out: Option<(Rect, bool, u16)>,
    /// Sidebar width in columns, whether it is hidden (prefix `b`), and whether
    /// it collapses into the 4-col live agent rail while coding (prefix `m`).
    pub sidebar_w: u16,
    pub sidebar_hidden: bool,
    pub sidebar_rail: bool,
    /// Animation frame counter for live braille spinners on working agents.
    pub anim_frame: usize,
    /// The terminal this Hiero runs in (`HC_TERMINAL_ID`), never attached.
    pub self_addr: Option<String>,
    /// A new snapshot came after a lost connection and the panes have not
    /// been checked yet (that waits until requests work again).
    reconnected: bool,
    /// The request connection works (the watcher's is events-only).
    client_up: bool,
    pub actions: Vec<Action>,
    drag: Option<Drag>,
    pub disconnected: Option<String>,
    pub connected_once: bool,
    pub quit: bool,
    pub launch_dir: String,
    flash: Option<Flash>,
    last_status: HashMap<String, WsStatus>,
    synced: bool,
    loaded: bool,
    /// The workspace to reopen once the document is first read.
    restore: Option<String>,
    /// Select / open these as soon as the document that holds them arrives.
    pending_sel: Option<String>,
    pending_open: Option<String>,
    /// A project's new environment was sent: once the document shows it, offer
    /// to restart the terminals that run with the old one.
    pending_env: Option<(String, BTreeMap<String, String>)>,
    /// Active live-selected theme preset (if changed during this session).
    pub active_theme: Option<String>,
    /// Theme preset confirmed via `ctrl+b C` to persist in `ui.json`.
    pub theme_override: Option<String>,
    /// Suppress desktop/bell alerts for the currently open workspace (`[notify] mute_active`).
    pub mute_active: bool,
    /// Cached git branch & dirty state, keyed by workspace folder path.
    pub git_info: HashMap<String, crate::git::GitInfo>,
    /// Active/latest workflow runs per workspace (`hiero-workflows` doc).
    pub workflows: crate::workflow::WorkflowDoc,
    /// Unique per-window driver id so two Hiero windows don't double-start a workflow stage.
    pub driver_id: String,
    /// Workspaces with a workflow action currently in flight.
    workflow_busy: HashSet<String>,
}

impl WsApp {
    pub fn new(prefix: Prefix, restore: Option<String>) -> WsApp {
        WsApp {
            doc: WsDoc::default(),
            set: TerminalSet::new(),
            focus: Focus::Sidebar,
            sel: String::new(),
            prefix,
            armed: false,
            dialog: None,
            open: None,
            slots: HashMap::new(),
            starting: HashSet::new(),
            recent: HashMap::new(),
            orphans: HashMap::new(),
            failed: HashSet::new(),
            auto_restore: true,
            scrollback: 5000,
            next_attempt: 0,
            zoom: None,
            copy: None,
            panes_area: ws_ui::areas(Rect::new(0, 0, 100, 30), false, ws_ui::SIDEBAR_W).panes,
            screen: Rect::new(0, 0, 100, 30),
            laid_out: None,
            sidebar_w: ws_ui::SIDEBAR_W,
            sidebar_hidden: false,
            sidebar_rail: false,
            anim_frame: 0,
            self_addr: None,
            reconnected: false,
            client_up: false,
            actions: Vec::new(),
            drag: None,
            disconnected: None,
            connected_once: false,
            quit: false,
            launch_dir: std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default(),
            flash: None,
            last_status: HashMap::new(),
            synced: false,
            loaded: false,
            restore,
            pending_sel: None,
            pending_open: None,
            pending_env: None,
            active_theme: None,
            theme_override: None,
            mute_active: false,
            git_info: HashMap::new(),
            workflows: crate::workflow::WorkflowDoc::default(),
            driver_id: format!("d{}-{}", std::process::id(), new_id("w")),
            workflow_busy: HashSet::new(),
        }
    }

    // ---- sidebar rows ---------------------------------------------------------

    /// Projects and, unless collapsed, their workspaces, in doc order.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for p in &self.doc.projects {
            rows.push(Row::Project(p.id.clone()));
            if !p.collapsed {
                rows.extend(p.workspaces.iter().map(|w| Row::Workspace(w.id.clone())));
            }
        }
        rows
    }

    fn sel_index(&self) -> Option<usize> {
        self.rows().iter().position(|r| r.id() == self.sel)
    }

    pub fn selected(&self) -> Option<Row> {
        self.rows().into_iter().find(|r| r.id() == self.sel)
    }

    /// The project the cursor is in (or the open workspace's, with no cursor).
    fn current_project(&self) -> Option<String> {
        if let Some((p, _)) = self.doc.workspace(&self.sel) {
            return Some(p.id.clone());
        }
        if self.doc.project(&self.sel).is_some() {
            return Some(self.sel.clone());
        }
        self.open.as_deref().and_then(|w| self.doc.workspace(w)).map(|(p, _)| p.id.clone())
    }

    fn move_sel(&mut self, by: i32) {
        let rows = self.rows();
        if rows.is_empty() {
            return;
        }
        let i = self.sel_index().unwrap_or(0) as i32;
        let j = (i + by).clamp(0, rows.len() as i32 - 1) as usize;
        self.sel = rows[j].id().to_string();
    }

    /// Keep the cursor on a visible row after the document changed.
    fn fix_sel(&mut self) {
        if self.sel_index().is_some() {
            return;
        }
        // Hidden inside a collapsed project: land on the project.
        if let Some((p, _)) = self.doc.workspace(&self.sel) {
            self.sel = p.id.clone();
            return;
        }
        self.sel = self.rows().first().map(|r| r.id().to_string()).unwrap_or_default();
    }

    // ---- status -------------------------------------------------------------

    pub fn ws_status(&self, id: &str) -> WsStatus {
        self.doc.workspace(id).map(|(_, w)| workspace::workspace_status(w, &self.set)).unwrap_or(WsStatus::None)
    }

    pub fn ws_git(&self, id: &str) -> Option<&crate::git::GitInfo> {
        let (_, w) = self.doc.workspace(id)?;
        self.git_info.get(&w.folder)
    }

    /// Unique non-empty workspace folders to poll for git branch/dirty state.
    pub fn git_folders(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for p in &self.doc.projects {
            for w in &p.workspaces {
                if !w.folder.is_empty() && seen.insert(w.folder.clone()) {
                    out.push(w.folder.clone());
                }
            }
        }
        out
    }

    pub fn tab_status(&self, tab: &Tab) -> WsStatus {
        workspace::tab_status(tab, &self.set)
    }

    pub fn pane_status(&self, id: &str) -> WsStatus {
        self.doc.pane(id).map(|(_, _, p)| workspace::pane_status(p, &self.set)).unwrap_or(WsStatus::None)
    }

    /// Live `herdr-core` terminal backing pane `id` (visible or hidden), if any.
    pub fn pane_terminal(&self, id: &str) -> Option<&Terminal> {
        let addr = self
            .slots
            .get(id)
            .and_then(|s| s.view.as_ref())
            .map(|v| v.addr.as_str())
            .or_else(|| self.doc.any_pane(id).and_then(|(_, _, p)| p.terminal.as_deref()))?;
        let t = self.set.terminals.get(addr)?;
        t.is_live().then_some(t)
    }

    /// Rich agent telemetry for pane `id`: `(status, status_ms)`.
    pub fn pane_telemetry(&self, id: &str) -> Option<(&Status, Option<u64>)> {
        let t = self.pane_terminal(id)?;
        let st = t.status.as_ref()?;
        Some((st, t.status_ms))
    }

    /// First workspace needing attention, plus optional top blocked message/kind and extra count.
    pub fn attention_detail(&self) -> Option<(String, String, Option<String>, usize)> {
        let mut iter = self.doc.projects.iter().flat_map(|p| {
            p.workspaces
                .iter()
                .filter(|w| workspace::workspace_status(w, &self.set) == WsStatus::Attention)
                .map(move |w| {
                    let detail = workspace_status_detail(w, &self.set, WsStatus::Attention);
                    (p.name.clone(), w.name.clone(), detail)
                })
        });
        let (p, w, detail) = iter.next()?;
        let extra = iter.count();
        Some((p, w, detail, extra))
    }

    pub fn project_status(&self, id: &str) -> WsStatus {
        self.doc.project(id).map(|p| workspace::project_status(p, &self.set)).unwrap_or(WsStatus::None)
    }

    /// Names of the open workspace and its project, as `(project, workspace)`.
    pub fn open_names(&self) -> Option<(&str, &str)> {
        let id = self.open.as_deref()?;
        let (p, w) = self.doc.workspace(id)?;
        Some((p.name.as_str(), w.name.as_str()))
    }

    /// The first workspace that needs you, as (project, workspace) names.
    #[cfg(test)]
    pub fn attention(&self) -> Option<(String, String)> {
        self.attention_summary().map(|(p, w, _)| (p, w))
    }

    /// First workspace needing attention, plus how many additional workspaces also need it.
    pub fn attention_summary(&self) -> Option<(String, String, usize)> {
        self.attention_detail().map(|(p, w, _, extra)| (p, w, extra))
    }

    /// Counts of `(working, attention, done)` workspaces across all projects.
    pub fn status_counts(&self) -> (usize, usize, usize) {
        let (mut working, mut attention, mut done) = (0, 0, 0);
        for p in &self.doc.projects {
            for w in &p.workspaces {
                match workspace::workspace_status(w, &self.set) {
                    WsStatus::Working => working += 1,
                    WsStatus::Attention => attention += 1,
                    WsStatus::Done => done += 1,
                    _ => {}
                }
            }
        }
        (working, attention, done)
    }

    /// True if any workspace currently has a working agent/program (drives spinner animation).
    pub fn has_working(&self) -> bool {
        self.doc
            .projects
            .iter()
            .flat_map(|p| &p.workspaces)
            .any(|w| workspace::workspace_status(w, &self.set) == WsStatus::Working)
    }

    fn statuses(&self) -> HashMap<String, WsStatus> {
        self.doc
            .projects
            .iter()
            .flat_map(|p| &p.workspaces)
            .map(|w| (w.id.clone(), workspace::workspace_status(w, &self.set)))
            .collect()
    }

    /// Alerts for workspaces that just moved into attention or done.
    fn status_alerts(&mut self) -> Vec<Alert> {
        let now = self.statuses();
        let mut alerts = Vec::new();
        if self.synced {
            for (id, s) in &now {
                let before = self.last_status.get(id).copied().unwrap_or(WsStatus::None);
                if *s == before {
                    continue;
                }
                if self.mute_active && self.open.as_deref() == Some(id.as_str()) {
                    continue;
                }
                let Some((p, w)) = self.doc.workspace(id) else { continue };
                let (what, fallback) = match s {
                    WsStatus::Attention => ("blocked", "needs you"),
                    WsStatus::Done => ("done", "is done"),
                    _ => continue,
                };
                let body = match workspace_status_detail(w, &self.set, *s) {
                    Some(detail) => format!("{} › {} — {detail}", p.name, w.name),
                    None => format!("{} › {} {fallback}", p.name, w.name),
                };
                alerts.push(Alert {
                    what: what.into(),
                    title: format!("{} › {}", p.name, w.name),
                    body,
                });
            }
        }
        self.last_status = now;
        alerts
    }

    // ---- incoming -------------------------------------------------------------

    pub fn on_watch(&mut self, msg: &WatchMsg) -> Vec<Alert> {
        match msg {
            WatchMsg::Snapshot { .. } => {
                // Not the first one: the core went away and is back (or events
                // were missed), so what the panes show may be out of date.
                let again = self.connected_once;
                self.set.apply_watch(msg);
                self.disconnected = None;
                self.connected_once = true;
                // A fresh snapshot is a new baseline, not a change.
                self.last_status = self.statuses();
                self.synced = true;
                // Only now do we know which terminals exist, so only now is
                // it safe to decide what is missing.
                if again {
                    self.reconnected = true;
                    self.try_recover();
                } else {
                    self.sync();
                }
                self.tick_workflows()
            }
            WatchMsg::Disconnected { error } => {
                self.client_up = false;
                // A restarted core may number its documents from scratch.
                self.doc.version = 0;
                self.workflows.version = 0;
                self.set.apply_watch(msg);
                self.disconnected = Some(error.clone());
                Vec::new()
            }
            WatchMsg::Event(e) => {
                if let EventData::Doc { name, version } = &e.data {
                    if name == workspace::DOC_NAME && *version > self.doc.version {
                        self.actions.push(Action::LoadDoc);
                    } else if name == crate::workflow::DOC_NAME && *version > self.workflows.version {
                        self.actions.push(Action::LoadWorkflows);
                    }
                }
                self.set.apply(e);
                // Only these can change a status or which terminals exist; the
                // rest (title, size, foreground, keep) are frequent and can't.
                // New kinds default to running it.
                let relevant = !matches!(
                    e.data,
                    EventData::Title { .. } | EventData::Size { .. } | EventData::Foreground(_) | EventData::Keep { .. }
                );
                if relevant {
                    // The loop no longer syncs every pass: a terminal that appeared or ended can change what a pane needs.
                    self.sync();
                    let mut alerts = self.status_alerts();
                    alerts.extend(self.tick_workflows());
                    alerts
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// A fresh copy of the document (first read, reload, or after our own edit).
    pub fn on_doc(&mut self, doc: WsDoc) {
        // A load or write reply that finished after a newer one: keep the newer.
        if doc.version != 0 && doc.version < self.doc.version {
            return;
        }
        // Panes on screen whose terminal the document dropped or swapped
        // (`hiero pane split --reuse`): show the pane's new one, started if
        // needed. Decided from the document alone: the old terminal may already
        // have ended, and the pane be busy attaching to it again. Our own
        // edits (a terminal we just started or show) don't count.
        let mut replaced: Vec<String> = self
            .slots
            .iter()
            .filter(|(id, _)| !self.starting.contains(*id))
            .filter_map(|(id, s)| {
                let was = self.doc.pane(id)?.2.terminal.as_ref()?;
                let now = doc.pane(id)?.2.terminal.as_ref();
                let ours = now.is_some_and(|n| s.view.as_ref().is_some_and(|v| &v.addr == n) || self.recent.get(id) == Some(n));
                (now != Some(was) && !ours).then(|| id.clone())
            })
            .collect();
        replaced.sort();
        self.doc = doc;
        for pane in replaced {
            self.restart(&pane, false, false);
        }
        if let Some(id) = self.pending_sel.take_if(|id| self.doc.project(id).is_some()) {
            self.sel = id;
        }
        if !self.loaded {
            self.loaded = true;
            // If the watcher snapshot arrived before the doc, establish the
            // status baseline now so pre-existing done/blocked workspaces don't alert.
            if self.synced {
                self.last_status = self.statuses();
            }
            match self.restore.take().filter(|id| self.doc.workspace(id).is_some()) {
                Some(id) => self.select_and_open(&id),
                None => self.focus = if self.sidebar_hidden { Focus::Workspace } else { Focus::Sidebar },
            }
        }
        if let Some(id) = self.pending_open.take_if(|id| self.doc.workspace(id).is_some()) {
            self.select_and_open(&id);
        }
        self.offer_restart();
        // The open workspace was deleted (here or from the CLI).
        if let Some(id) = &self.open
            && self.doc.workspace(id).is_none()
        {
            self.open = None;
        }
        self.fix_sel();
        self.sync();
    }

    pub(super) fn select_and_open(&mut self, id: &str) {
        self.sel = id.to_string();
        self.focus = Focus::Workspace;
        self.open_workspace(id);
    }


    // ---- messages -------------------------------------------------------------

    pub fn flash_error(&mut self, msg: &str) {
        self.flash = Some(Flash { msg: msg.into(), error: true, at: Instant::now() });
    }

    pub fn flash_info(&mut self, msg: &str) {
        self.flash = Some(Flash { msg: msg.into(), error: false, at: Instant::now() });
    }

    /// A document update failed: show the error and reload so any optimistic
    /// local edits revert to the core's state.
    pub fn on_update_err(&mut self, msg: &str) {
        self.flash_error(msg);
        self.actions.push(Action::LoadDoc);
    }

    /// The message to show now, and whether it is an error.
    pub fn current_flash(&self) -> Option<(&str, bool)> {
        self.flash.as_ref().filter(|f| f.at.elapsed() < Duration::from_secs(5)).map(|f| (f.msg.as_str(), f.error))
    }

}

/// Extract the most informative OSC 7501 status detail (`kind: msg`, `msg`, or `kind`)
/// from a workspace's live panes matching `state`.
fn workspace_status_detail(w: &Workspace, set: &TerminalSet, state: WsStatus) -> Option<String> {
    w.all_panes()
        .into_iter()
        .filter_map(|pane| pane.terminal.as_deref().and_then(|a| set.terminals.get(a)))
        .filter(|t| {
            t.is_live()
                && match state {
                    WsStatus::Attention => matches!(t.agent_state(), AgentState::Blocked | AgentState::Error),
                    WsStatus::Done => t.agent_state() == AgentState::Done,
                    _ => false,
                }
        })
        .filter_map(|t| t.status.as_ref())
        .find_map(|s| {
            let msg = s.msg.trim();
            let kind = s.kind.as_deref().filter(|k| !k.is_empty());
            match (kind, msg.is_empty()) {
                (Some(k), false) => Some(format!("{k}: {msg}")),
                (Some(k), true) => Some(k.to_string()),
                (None, false) => Some(msg.to_string()),
                (None, true) => None,
            }
        })
}

/// The panes of a project whose terminal is running now, with where they are
/// (workspace › tab › name or command). Never the terminal Hiero itself runs in.
pub fn running_panes(doc: &WsDoc, set: &TerminalSet, project: &str, self_addr: Option<&str>) -> Vec<(String, String)> {
    let Some(p) = doc.project(project) else { return vec![] };
    let mut out = vec![];
    for w in &p.workspaces {
        for t in &w.tabs {
            for pane in t.all_panes() {
                let Some(addr) = &pane.terminal else { continue };
                if self_addr == Some(addr.as_str()) || fate(set.get(addr)) != Fate::Running {
                    continue;
                }
                let what = pane.name.as_deref().or(pane.command.as_deref()).unwrap_or("shell");
                out.push((pane.id.clone(), format!("{} › {} › {what}", w.name, t.name)));
            }
        }
    }
    out
}

/// Current UNIX timestamp in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Compact elapsed duration since `since_ms` (e.g. `12s`, `4m`, `2h`, `1d`).
pub fn format_elapsed(since_ms: Option<u64>, now_ms: u64) -> Option<String> {
    let since = since_ms?;
    if since == 0 {
        return None;
    }
    let secs = now_ms.saturating_sub(since) / 1000;
    let s = if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    };
    Some(s)
}

mod dialogs;
pub use dialogs::is_existing_dir;
mod inbox;
pub use inbox::{InboxEntry, InboxState};
mod input;
mod mouse;
mod panes;
mod workflow;
pub use workflow::WorkflowModal;

#[cfg(test)]
mod tests;
