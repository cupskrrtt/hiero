//! The workspace screen's event loop: keys, core events, the attached panes.

use crate::theme::Theme;
use crate::workflow::{self, RunStatus, WorkflowDoc, WorkflowRun, WorkflowSpec};
use crate::workspace::{self, Dir, WsDoc, WsOp, new_id};
use crate::ws_app::{Action, ENV_PANE, ENV_WS, LABEL_PANE, LABEL_PROJECT, LABEL_WS, Out, Plan, WsApp};
use crate::{config, keys, notify, ws_ui};
use anyhow::Result;
use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event as TermEvent, EventStream,
};
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use crossterm::execute;
use futures_core::Stream;
use hc_client::{AttachParams, AttachStream, Client, ErrorKind, Filter, StreamMsg, WatchMsg, Watcher, endpoint};
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::CellDiffOption;
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::Modifier;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;

/// Shared byte sink for `CrosstermBackend` so `FrameBackend` can build an entire
/// frame in one reusable buffer and write it to stdout in a single call.
#[derive(Clone)]
struct FrameSink(Rc<RefCell<Vec<u8>>>);

impl Write for FrameSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Buffered `CrosstermBackend` that builds each whole frame in one `Vec<u8>`
/// and defers `Show` until `set_cursor_position` has moved the cursor there.
///
/// `ratatui`'s `Terminal::draw` calls `show_cursor()` *before*
/// `set_cursor_position()`, and `CrosstermBackend` flushes on both calls via
/// `execute!`. Under Windows ConPTY that split frames across multiple
/// `WriteConsoleW` calls and flashed the visible cursor over spinners and
/// repainted cells before moving it back.
struct FrameBackend {
    inner: CrosstermBackend<FrameSink>,
    buf: Rc<RefCell<Vec<u8>>>,
    want_cursor: bool,
    cols: u16,
}

impl FrameBackend {
    fn new() -> Self {
        let buf = Rc::new(RefCell::new(Vec::with_capacity(1 << 16)));
        Self { inner: CrosstermBackend::new(FrameSink(buf.clone())), buf, want_cursor: false, cols: 0 }
    }
}

impl Backend for FrameBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, mut content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        use unicode_width::UnicodeWidthStr as _;
        let max_x = self.cols.saturating_sub(1);
        let mut pending: Option<(u16, u16, &'a ratatui::buffer::Cell)> = None;
        let mut done = false;
        while !done {
            // Split right after non-ASCII cells so the next cell gets an explicit
            // MoveTo instead of drifting when Windows Terminal disagrees on glyph width.
            let mut broke = false;
            self.inner.draw(std::iter::from_fn(|| {
                if broke {
                    return None;
                }
                let Some((x, y, cell)) = pending.take().or_else(|| content.next()) else {
                    done = true;
                    return None;
                };
                let sym = cell.symbol();
                let is_wide = match cell.diff_option {
                    CellDiffOption::ForcedWidth(w) => w.get() > 1,
                    CellDiffOption::Skip => false,
                    _ => sym.width() > 1,
                };
                if is_wide && x < max_x {
                    pending = Some((x, y, cell));
                    broke = true;
                    return None;
                }
                if !sym.is_ascii() {
                    broke = true;
                }
                Some((x, y, cell))
            }))?;
            if let Some((x, y, cell)) = pending.take() {
                // Blank the continuation column first so a wide glyph rendered narrow
                // by Windows Terminal never exposes a stale cell underneath.
                let mut blank = ratatui::buffer::Cell::EMPTY;
                blank.bg = cell.bg;
                self.inner.draw([(x + 1, y, &blank), (x, y, cell)].into_iter())?;
            }
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.want_cursor = false;
        Ok(())
    }

    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.want_cursor = true;
        Ok(())
    }

    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> std::io::Result<()> {
        let pos = position.into();
        crossterm::queue!(&mut self.inner, MoveTo(pos.x, pos.y))?;
        if self.want_cursor {
            crossterm::queue!(&mut self.inner, Show)?;
        }
        Ok(())
    }

    fn clear(&mut self) -> std::io::Result<()> {
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> std::io::Result<()> {
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> std::io::Result<Size> {
        self.inner.size()
    }

    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

type Term = ratatui::Terminal<FrameBackend>;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{Instant, interval};

const RECONNECT_DELAY: Duration = Duration::from_secs(1);
/// The longest the screen goes without a redraw while panes stream output.
const FRAME: Duration = Duration::from_millis(16);
/// Upper bound on holding a draw while a pane is inside a synchronized update
/// (`CSI ? 2026 h` .. `CSI ? 2026 l`), so a stuck program can't freeze the UI.
const SYNC_TIMEOUT: Duration = Duration::from_millis(120);

enum Msg {
    Connected(Result<(Client, String), String>),
    Doc(Result<WsDoc, String>),
    /// A change we made; an error is shown, the doc is taken as the new truth.
    Updated(Result<WsDoc, String>),
    /// A background start finished (its terminal is recorded in the doc first).
    Started { pane: String, result: Result<String, String> },
    Opened { pane: String, attempt: u64, addr: String, cols: u16, rows: u16, result: Result<Box<AttachStream>, String> },
    Preview { addr: String, result: Result<String, String> },
    AgentAction { addr: String, what: &'static str, result: Result<(), String> },
    GitStatus(HashMap<String, crate::git::GitInfo>),
    Workflows(Result<WorkflowDoc, String>),
    WorkflowDone { workspace: String, result: Result<WorkflowDoc, String> },
    Flash { msg: String, error: bool },
}

/// What the event loop asks a pane's task to do with its stream.
enum PaneCmd {
    Input(Vec<u8>),
    Resize(u16, u16),
    Focus(bool),
    /// Detach; the program keeps running.
    Close,
}

/// The loop's side of a pane's task.
struct Handle {
    attempt: u64,
    cmd: mpsc::UnboundedSender<PaneCmd>,
    task: tokio::task::JoinHandle<()>,
}

/// Output or the end of a pane's stream, tagged with the attempt it belongs to.
struct StreamOut {
    pane: String,
    attempt: u64,
    msg: StreamMsg,
}

/// Chunks of pane output the loop has not consumed yet, over all panes. A
/// chunk is only credited back to the core once it is in here, so a program
/// that floods faster than we parse and draw is held back by the core's
/// flow control instead of piling up in memory. (Each pane's task may hold
/// one more chunk while it waits for room.)
const STREAM_QUEUE: usize = 64;

/// One task per attached pane owns its stream (`next` needs `&mut`) and
/// waits on both the stream and the loop's commands. Output goes to the loop
/// through the bounded `out` channel tagged with the pane and attempt. It
/// ends when the stream closes or the loop says so.
///
/// Every branch future is cancel-safe (`reserve`, `next`, `recv`); every
/// socket write happens in a branch body and runs to completion. A task
/// asks for room in the queue only while it holds a chunk: panes that are
/// attached but quiet (hidden tabs) must not use the queue up.
async fn pane_task(
    pane: String,
    attempt: u64,
    mut stream: AttachStream,
    mut cmds: mpsc::UnboundedReceiver<PaneCmd>,
    out: mpsc::Sender<StreamOut>,
) {
    // A chunk taken off the stream that waits for room in the queue.
    let mut held: Option<StreamMsg> = None;
    loop {
        tokio::select! {
            msg = stream.next(), if held.is_none() => held = Some(msg),
            room = out.reserve(), if held.is_some() => {
                let (Ok(room), Some(msg)) = (room, held.take()) else { return };
                let closed = matches!(msg, StreamMsg::Closed(_));
                let credit = if let StreamMsg::Data(b) = &msg { b.len() } else { 0 };
                room.send(StreamOut { pane: pane.clone(), attempt, msg });
                if credit > 0 {
                    stream.credit(credit).await;
                }
                if closed {
                    return;
                }
            }
            cmd = cmds.recv() => match cmd {
                Some(PaneCmd::Input(b)) => { let _ = stream.input(&b).await; }
                Some(PaneCmd::Resize(c, r)) => { let _ = stream.resize(c, r).await; }
                Some(PaneCmd::Focus(g)) => { let _ = stream.focus(g).await; }
                Some(PaneCmd::Close) | None => {
                    stream.close().await;
                    return;
                }
            },
        }
    }
}

pub async fn run(config_error: Option<String>) -> Result<()> {
    let path = endpoint::socket_path();
    let mut watch = Watcher::spawn(path.clone(), Filter::default());
    // init() sets up raw mode, the alternate screen and the panic hook; we draw through our own single-write frame buffer.
    drop(ratatui::init());
    let mut term = Term::new(FrameBackend::new())?;
    // ratatui's own panic hook restores raw mode and the screen but not the
    // mouse or cursor; without this a crash leaves the shell without a cursor or printing mouse escapes.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(std::io::stdout(), EndSynchronizedUpdate, Show, DisableMouseCapture, DisableBracketedPaste);
        previous(info);
    }));
    // Some Windows consoles refuse bracketed paste (pastes then arrive as keys); that's fine.
    if let Err(e) = execute!(std::io::stdout(), EnableBracketedPaste) {
        tracing::debug!("bracketed paste unavailable: {e}");
    }
    if config::get().workspace.mouse {
        execute!(std::io::stdout(), EnableMouseCapture)?;
    }
    let result = event_loop(&mut term, &mut watch, path, config_error).await;
    let _ = execute!(std::io::stdout(), EndSynchronizedUpdate, Show, DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    result
}

async fn event_loop(
    term: &mut Term,
    watch: &mut mpsc::Receiver<WatchMsg>,
    path: PathBuf,
    config_error: Option<String>,
) -> Result<()> {
    let saved = config::load_ui_state();
    let (mut theme, active_theme, theme_override) = match saved.theme_preset.as_deref().and_then(|p| Theme::preset(p).ok().map(|t| (t, p.to_string()))) {
        Some((t, name)) => (t, name.clone(), Some(name)),
        None => (config::get().theme(), config::get().theme.preset.clone(), None),
    };
    let mut app = WsApp::new(config::get().prefix(), saved.workspace);
    app.active_theme = Some(active_theme);
    app.theme_override = theme_override;
    app.sidebar_rail = saved.sidebar_rail.unwrap_or(true);
    app.mute_active = config::get().notify.mute_active;
    app.set_sidebar(saved.sidebar_width, saved.sidebar_hidden);
    app.auto_restore = config::get().workspace.restore;
    app.scrollback = config::get().workspace.scrollback;
    app.self_addr = std::env::var("HC_TERMINAL_ID").ok().filter(|s| !s.is_empty());
    if let Some(e) = config_error {
        tracing::warn!("{e}");
        app.flash_error(&format!("config ignored: {e}"));
    } else if let Some(w) = config::get().ignored_warning() {
        tracing::warn!("{w}");
        app.flash_info(&w);
    }
    let mut keys = EventStream::new();

    let mut client: Option<Client> = None;
    let mut connecting = false;
    let mut next_connect = Instant::now();
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let (out_tx, mut out_rx) = mpsc::channel::<StreamOut>(STREAM_QUEUE);
    // The task of each attached pane, by pane id.
    let mut handles: HashMap<String, Handle> = HashMap::new();
    // The pane that last got the focus event.
    let mut last_focus: Option<String> = None;
    let mut slow = interval(Duration::from_secs(1));
    let mut anim = interval(Duration::from_millis(120));
    let mut last_draw = Instant::now() - FRAME;
    // The screen size, asked of the terminal at start and on a resize event only.
    let mut size = term.size()?;
    // Something visible may have changed since the last draw.
    let mut dirty = true;
    // Clear the outer terminal before the next draw (fixes stale cells on Windows
    // consoles after resizes, layout changes, or popup closes).
    let mut full_repaint = false;
    let mut last_rects: Vec<(String, Rect)> = Vec::new();
    let mut last_overlay = OverlayState::default();
    let mut was_dragging = false;
    let mut last_open_ws: Option<String> = None;
    let mut git_in_flight = false;
    let mut git_refresh_due = false;
    let mut git_ticks: u8 = 0;
    // When a visible pane entered DEC mode 2026 (synchronized output).
    let mut sync_since: Option<Instant> = None;

    loop {
        if client.is_none() && !connecting && Instant::now() >= next_connect {
            connecting = true;
            let (tx, path) = (tx.clone(), path.clone());
            tokio::spawn(async move {
                let r = async {
                    let c = Client::connect_to(&path).await?;
                    let name = c.hello().await?.core.name;
                    Ok::<_, hc_client::Error>((c, name))
                }
                .await
                .map_err(|e| e.to_string());
                let _ = tx.send(Msg::Connected(r));
            });
        }

        // Cheap unless the screen, the banner or the sidebar changed; a layout
        // change inside the app syncs the panes itself.
        app.set_screen(Rect::new(0, 0, size.width, size.height));

        let actions = std::mem::take(&mut app.actions);
        dirty |= !actions.is_empty();
        dispatch_actions(actions, &mut app, &client, &path, &tx, &mut handles, &mut theme, &mut full_repaint, &mut dirty);

        // Tell the programs which pane has the keyboard.
        let focused = app.focused_pane();
        if focused != last_focus {
            for (id, gained) in [(&last_focus, false), (&focused, true)] {
                if let Some(h) = id.as_ref().and_then(|id| handles.get(id)) {
                    let _ = h.cmd.send(PaneCmd::Focus(gained));
                }
            }
            last_focus = focused;
        }

        if app.open != last_open_ws {
            last_open_ws = app.open.clone();
            git_refresh_due = true;
        }
        if git_refresh_due && !git_in_flight {
            let folders = app.git_folders();
            git_refresh_due = false;
            if !folders.is_empty() {
                git_in_flight = true;
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let map: HashMap<String, crate::git::GitInfo> = folders
                        .into_iter()
                        .filter_map(|f| crate::git::status(std::path::Path::new(&f)).map(|info| (f, info)))
                        .collect();
                    let _ = tx.send(Msg::GitStatus(map));
                });
            }
        }

        // Trigger a full repaint when panes move/switch, a border drag finishes,
        // or any popup/drawer/sheet/bottom overlay closes, swaps, or shrinks.
        let rects = app.pane_rects();
        let dragging = app.is_dragging_border();
        let overlay = overlay_state(&app);
        let overlay_changed = overlay_closed(last_overlay, overlay);
        if !dragging && (rects != last_rects || was_dragging || overlay_changed) {
            if !last_rects.is_empty() || was_dragging || overlay_changed {
                full_repaint = true;
            }
            last_rects = rects;
        }
        was_dragging = dragging;
        last_overlay = overlay;

        // Hold off drawing while a visible pane is mid-frame in DEC mode 2026
        // (synchronized output), up to SYNC_TIMEOUT, so streaming LLM TUIs
        // don't paint half-erased frames.
        if app.any_pane_syncing() {
            sync_since.get_or_insert_with(Instant::now);
        } else {
            sync_since = None;
        }
        let sync_hold = sync_since.is_some_and(|since| since.elapsed() < SYNC_TIMEOUT);

        // Draw once the queue is drained, or at least every frame while a pane
        // streams fast. Drawing after every chunk can't keep up when output
        // floods in (slow consoles, ConPTY on Windows): the screen then lags
        // seconds behind and shows old frames mixed with new ones.
        if dirty && !sync_hold && ((rx.is_empty() && out_rx.is_empty()) || last_draw.elapsed() >= FRAME) {
            paint_frame(term, &app, &theme, &mut full_repaint)?;
            last_draw = Instant::now();
            dirty = false;
        }

        let resync = app.next_resync().map(Instant::from_std);
        let sync_deadline = if dirty && sync_hold { sync_since.map(|s| s + SYNC_TIMEOUT) } else { None };
        tokio::select! {
            // A resized pane has held still: take its screen again.
            _ = tokio::time::sleep_until(resync.unwrap_or_else(Instant::now)), if resync.is_some() => {
                app.resync_due(std::time::Instant::now());
            }
            // A pane stayed in synchronized output too long: draw anyway.
            _ = tokio::time::sleep_until(sync_deadline.unwrap_or_else(Instant::now)), if sync_deadline.is_some() => {}
            // Smooth braille spinner tick while any agent/program is working.
            _ = anim.tick(), if app.has_working() => {
                app.anim_frame = app.anim_frame.wrapping_add(1);
                dirty = true;
            }
            ev = std::future::poll_fn(|cx| std::pin::Pin::new(&mut keys).poll_next(cx)) => match ev {
                Some(Ok(TermEvent::Key(k))) if keys::is_input(k.kind) => {
                    dirty = true;
                    let k = keys::strip_altgr(k);
                    if let Some(out) = app.on_key(k) {
                        let bytes = match out {
                            Out::Key(k) if app.focused_win32_input() => {
                                keys::encode_win32(k).or_else(|| keys::encode(k, app.focused_app_cursor()))
                            }
                            Out::Key(k) => keys::encode(k, app.focused_app_cursor()),
                            Out::Bytes(b) => Some(b),
                        };
                        if let Some(b) = bytes {
                            send_input(&handles, &app, b);
                        }
                    }
                }
                Some(Ok(TermEvent::Paste(text))) => {
                    dirty = true;
                    if let Some(text) = app.on_paste(&text) {
                        let bytes = if app.focused_bracketed_paste() {
                            keys::bracketed_paste(&text)
                        } else {
                            text
                        };
                        send_input(&handles, &app, bytes.into_bytes());
                    }
                }
                Some(Ok(TermEvent::Mouse(m))) => {
                    // A plain pointer move changes nothing we draw.
                    dirty |= !matches!(m.kind, crossterm::event::MouseEventKind::Moved);
                    if let Some((pane, bytes)) = app.on_mouse(m)
                        && let Some(h) = handles.get(&pane)
                    {
                        let _ = h.cmd.send(PaneCmd::Input(bytes));
                    }
                }
                // The next pass lays the panes out for the new size.
                Some(Ok(TermEvent::Resize(_, _))) => {
                    size = term.size()?;
                    full_repaint = true;
                    dirty = true;
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e.into()),
                None => break,
            },
            msg = watch.recv() => {
                let Some(msg) = msg else { break };
                dirty = true;
                if matches!(msg, WatchMsg::Disconnected { .. }) {
                    client = None;
                }
                notify::alert_all(app.on_watch(&msg));
            }
            Some(msg) = rx.recv() => {
                dirty = true;
                if matches!(msg, Msg::Doc(Ok(_)) | Msg::Updated(Ok(_))) {
                    git_refresh_due = true;
                }
                if matches!(msg, Msg::GitStatus(_)) {
                    git_in_flight = false;
                }
                handle_msg(msg, &mut app, &mut client, &mut connecting, &mut next_connect, &tx, &out_tx, &mut handles);
            }
            Some(first) = out_rx.recv() => {
                // Output of a pane that is not on screen changes nothing we draw.
                dirty |= on_stream_out(&mut app, &mut handles, first);
                // Several chunks per pass: a full pass (actions, draw check) per chunk is wasted work under a flood.
                for _ in 0..STREAM_BATCH {
                    if last_draw.elapsed() >= FRAME {
                        break;
                    }
                    let Ok(next) = out_rx.try_recv() else { break };
                    dirty |= on_stream_out(&mut app, &mut handles, next);
                }
            }
            _ = slow.tick() => {
                app.on_tick(); // also lets a message in the bottom bar expire
                git_ticks = git_ticks.wrapping_add(1);
                if git_ticks.is_multiple_of(5) {
                    git_refresh_due = true;
                }
                dirty = true;
            }
        }
        if app.quit {
            break;
        }
    }
    let mut state = config::load_ui_state();
    state.workspace = app.open.clone();
    state.sidebar_width = Some(app.sidebar_w);
    state.sidebar_hidden = app.sidebar_hidden;
    state.sidebar_rail = Some(app.sidebar_rail);
    state.theme_preset = app.theme_override.clone();
    config::save_ui_state(&state);
    // Detach every stream cleanly; the programs keep running.
    let mut tasks = Vec::with_capacity(handles.len());
    for (_, h) in handles.drain() {
        let _ = h.cmd.send(PaneCmd::Close);
        tasks.push(h.task);
    }
    let _ = tokio::time::timeout(Duration::from_millis(350), async {
        for task in tasks {
            let _ = task.await;
        }
    })
    .await;
    Ok(())
}

const NOT_CONNECTED: &str = "not connected to herdr-core";

#[allow(clippy::too_many_arguments)]
fn dispatch_actions(
    actions: Vec<Action>,
    app: &mut WsApp,
    client: &Option<Client>,
    path: &std::path::Path,
    tx: &mpsc::UnboundedSender<Msg>,
    handles: &mut HashMap<String, Handle>,
    theme: &mut Theme,
    full_repaint: &mut bool,
    dirty: &mut bool,
) {
    for action in actions {
        match action {
            Action::Detach(pane) => {
                if let Some(h) = handles.remove(&pane) {
                    let _ = h.cmd.send(PaneCmd::Close);
                }
            }
            Action::Resize { pane, cols, rows } => {
                if let Some(h) = handles.get(&pane) {
                    let _ = h.cmd.send(PaneCmd::Resize(cols, rows));
                }
            }
            // After any resize on the same channel, so the terminal has the size first.
            Action::SizeReport { pane, cols, rows } => {
                if let Some(h) = handles.get(&pane) {
                    let _ = h.cmd.send(PaneCmd::Input(format!("\x1b[48;{rows};{cols};0;0t").into_bytes()));
                }
            }
            Action::Clipboard(text) => crate::copy::to_clipboard(&text),
            Action::LoadDoc => {
                if let Some(c) = client {
                    let (c, tx) = (c.clone(), tx.clone());
                    tokio::spawn(async move {
                        let _ = tx.send(Msg::Doc(workspace::load(&c).await));
                    });
                }
            }
            Action::Update(ops) => match client {
                Some(c) => {
                    let (c, tx) = (c.clone(), tx.clone());
                    tokio::spawn(async move {
                        let _ = tx.send(Msg::Updated(workspace::update(&c, &ops).await));
                    });
                }
                None => app.flash_error(NOT_CONNECTED),
            },
            Action::UpdateThenKill { ops, kill } => match client {
                Some(c) => {
                    let (c, tx) = (c.clone(), tx.clone());
                    tokio::spawn(async move {
                        let res = workspace::update(&c, &ops).await;
                        let ok = res.is_ok();
                        let _ = tx.send(Msg::Updated(res));
                        if ok {
                            for a in kill {
                                kill_and_remove(&c, &a).await;
                            }
                        }
                    });
                }
                None => app.flash_error(NOT_CONNECTED),
            },
            Action::CreateWorktreeWorkspace { repo, folder, branch, mut ops } => match client {
                Some(c) => {
                    let (c, tx) = (c.clone(), tx.clone());
                    tokio::spawn(async move {
                        let (r, f, b) = (repo.clone(), folder.clone(), branch.clone());
                        let created = tokio::task::spawn_blocking(move || {
                            crate::git::create_worktree(std::path::Path::new(&r), std::path::Path::new(&f), &b)
                        })
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()));
                        let canonical = match created {
                            Ok(p) => p,
                            Err(e) => {
                                let _ = tx.send(Msg::Updated(Err(e)));
                                return;
                            }
                        };
                        for op in &mut ops {
                            if let WsOp::AddWorkspace { folder, .. } = op {
                                *folder = canonical.clone();
                            }
                        }
                        let res = workspace::update(&c, &ops).await;
                        if res.is_err() {
                            let (r, f, b) = (repo, canonical, branch);
                            let _ = tokio::task::spawn_blocking(move || {
                                let _ = crate::git::remove_worktree(std::path::Path::new(&r), std::path::Path::new(&f), Some(&b));
                            })
                            .await;
                        }
                        let _ = tx.send(Msg::Updated(res));
                    });
                }
                None => app.flash_error(NOT_CONNECTED),
            },
            Action::DeleteWorktreeWorkspace { ops, kill, repo, folder, branch } => match client {
                Some(c) => {
                    let (c, tx) = (c.clone(), tx.clone());
                    tokio::spawn(async move {
                        let (r, f, b) = (repo.clone(), folder.clone(), branch.clone());
                        let check = tokio::task::spawn_blocking(move || {
                            crate::git::check_removable(std::path::Path::new(&r), std::path::Path::new(&f), Some(&b))
                        })
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()));
                        if let Err(e) = check {
                            let _ = tx.send(Msg::Flash { msg: e, error: true });
                            return;
                        }
                        // End terminals first so shells release directory handles on Windows before `git worktree remove`.
                        for a in kill {
                            kill_and_remove(&c, &a).await;
                        }
                        let res = workspace::update(&c, &ops).await;
                        let ok = res.is_ok();
                        let _ = tx.send(Msg::Updated(res));
                        if ok {
                            tokio::time::sleep(Duration::from_millis(150)).await;
                            let (r, f, b) = (repo, folder, branch.clone());
                            let removed = tokio::task::spawn_blocking(move || {
                                crate::git::remove_worktree(std::path::Path::new(&r), std::path::Path::new(&f), Some(&b))
                            })
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()));
                            match removed {
                                Ok(()) => {
                                    let _ = tx.send(Msg::Flash { msg: format!("removed worktree ({branch})"), error: false });
                                }
                                Err(e) => {
                                    let _ = tx.send(Msg::Flash { msg: format!("workspace deleted, but {e}"), error: true });
                                }
                            }
                        }
                    });
                }
                None => app.flash_error(NOT_CONNECTED),
            },
            Action::Kill(addrs) => {
                if let Some(c) = client {
                    let c = c.clone();
                    tokio::spawn(async move {
                        for a in addrs {
                            kill_and_remove(&c, &a).await;
                        }
                    });
                }
            }
            Action::Start { pane, params } => match client {
                Some(c) => {
                    tokio::spawn(start_pane(c.clone(), pane, params, tx.clone()));
                }
                None => app.on_started(&pane, Err(NOT_CONNECTED.into())),
            },
            Action::Open { plan, attempt, cols, rows } => match client {
                Some(c) => {
                    tokio::spawn(open_pane(c.clone(), path.to_path_buf(), plan, attempt, (cols, rows), tx.clone()));
                }
                None => {
                    let pane = plan.pane().to_string();
                    app.on_opened(&pane, attempt, Err(NOT_CONNECTED.into()));
                }
            },
            Action::Redraw => {
                *full_repaint = true;
                *dirty = true;
            }
            Action::SetTheme(preset) => {
                *theme = match preset {
                    Some(name) => Theme::preset(&name).unwrap_or_else(|_| config::get().theme()),
                    None => config::get().theme(),
                };
                *full_repaint = true;
                *dirty = true;
            }
            Action::ReadPreview { addr, lines } => match client {
                Some(c) => {
                    let (c, tx) = (c.clone(), tx.clone());
                    tokio::spawn(async move {
                        let result = c.read(&addr, lines).await.map(|r| r.text).map_err(|e| e.to_string());
                        let _ = tx.send(Msg::Preview { addr, result });
                    });
                }
                None => app.on_preview(&addr, Err(NOT_CONNECTED.into())),
            },
            Action::SendText { addr, text, force } => {
                run_agent_action(app, client, tx, addr, "sent reply", move |c, a| async move {
                    c.send_with(&a, &text, force).await.map(|_| ())
                });
            }
            Action::SendKeys { addr, keys } => {
                run_agent_action(app, client, tx, addr, "sent keys", move |c, a| async move {
                    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
                    c.keys(&a, &refs).await.map(|_| ())
                });
            }
            Action::Interrupt { addr } => {
                run_agent_action(app, client, tx, addr, "interrupted", move |c, a| async move {
                    c.interrupt(&a).await.map(|_| ())
                });
            }
            Action::LoadWorkflows => {
                if let Some(c) = client {
                    let (c, tx) = (c.clone(), tx.clone());
                    tokio::spawn(async move {
                        let _ = tx.send(Msg::Workflows(workflow::load(&c).await));
                    });
                }
            }
            Action::WorkflowStart { workspace, task, spec, reuse_pane } => match client {
                Some(c) => {
                    let (c, tx, driver) = (c.clone(), tx.clone(), app.driver_id.clone());
                    tokio::spawn(async move {
                        let result =
                            workflow_start(c, driver, workspace.clone(), task, spec, reuse_pane, tx.clone()).await;
                        let _ = tx.send(Msg::WorkflowDone { workspace, result });
                    });
                }
                None => {
                    notify::alert_all(app.on_workflow_done(&workspace, Err(NOT_CONNECTED.into())));
                }
            },
            Action::WorkflowAdvance { workspace, stage, retry, failed_terminal } => match client {
                Some(c) => {
                    let (c, tx, driver) = (c.clone(), tx.clone(), app.driver_id.clone());
                    tokio::spawn(async move {
                        let result =
                            workflow_advance(c, driver, workspace.clone(), stage, retry, failed_terminal, tx.clone()).await;
                        let _ = tx.send(Msg::WorkflowDone { workspace, result });
                    });
                }
                None => {
                    notify::alert_all(app.on_workflow_done(&workspace, Err(NOT_CONNECTED.into())));
                }
            },
            Action::WorkflowSetStatus { workspace, status, note, next_stage } => match client {
                Some(c) => {
                    let (c, tx) = (c.clone(), tx.clone());
                    tokio::spawn(async move {
                        let ws = workspace.clone();
                        let result = workflow::update(&c, |doc| {
                            if let Some(run) = doc.runs.get_mut(&ws) {
                                run.status = status;
                                run.note = note.clone();
                                if let Some(next) = next_stage {
                                    run.stage = next;
                                    run.pane = None;
                                    run.terminal = None;
                                }
                            }
                        })
                        .await;
                        let _ = tx.send(Msg::WorkflowDone { workspace, result });
                    });
                }
                None => {
                    notify::alert_all(app.on_workflow_done(&workspace, Err(NOT_CONNECTED.into())));
                }
            },
            Action::WorkflowStop { workspace, terminal } => match client {
                Some(c) => {
                    let (c, tx) = (c.clone(), tx.clone());
                    tokio::spawn(async move {
                        if let Some(addr) = terminal {
                            kill_and_remove(&c, &addr).await;
                        }
                        let ws = workspace.clone();
                        let result = workflow::update(&c, |doc| {
                            if let Some(run) = doc.runs.get_mut(&ws) {
                                run.status = RunStatus::Stopped;
                                run.note = "stopped by user".into();
                            }
                        })
                        .await;
                        let _ = tx.send(Msg::WorkflowDone { workspace, result });
                    });
                }
                None => {
                    notify::alert_all(app.on_workflow_done(&workspace, Err(NOT_CONNECTED.into())));
                }
            },
        }
    }
}

fn run_agent_action<F, Fut>(
    app: &mut WsApp,
    client: &Option<Client>,
    tx: &mpsc::UnboundedSender<Msg>,
    addr: String,
    what: &'static str,
    f: F,
) where
    F: FnOnce(Client, String) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = hc_client::Result<()>> + Send + 'static,
{
    match client {
        Some(c) => {
            let (c, tx) = (c.clone(), tx.clone());
            tokio::spawn(async move {
                let result = f(c, addr.clone()).await.map_err(|e| e.to_string());
                let _ = tx.send(Msg::AgentAction { addr, what, result });
            });
        }
        None => app.on_agent_action(&addr, what, Err(NOT_CONNECTED.into())),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_msg(
    msg: Msg,
    app: &mut WsApp,
    client: &mut Option<Client>,
    connecting: &mut bool,
    next_connect: &mut Instant,
    tx: &mpsc::UnboundedSender<Msg>,
    out_tx: &mpsc::Sender<StreamOut>,
    handles: &mut HashMap<String, Handle>,
) {
    match msg {
        Msg::Connected(Ok((c, _name))) => {
            *connecting = false;
            let (c2, tx2) = (c.clone(), tx.clone());
            tokio::spawn(async move {
                let _ = tx2.send(Msg::Doc(workspace::load(&c2).await));
                let _ = tx2.send(Msg::Workflows(workflow::load(&c2).await));
            });
            *client = Some(c);
            app.on_connected();
        }
        Msg::Connected(Err(e)) => {
            *connecting = false;
            tracing::debug!("request connection failed: {e}");
            *next_connect = Instant::now() + RECONNECT_DELAY;
        }
        Msg::Doc(Ok(doc)) | Msg::Updated(Ok(doc)) => app.on_doc(doc),
        Msg::Doc(Err(e)) => {
            tracing::debug!("load doc: {e}");
            app.flash_error(&format!("can't read workspaces: {e}"));
        }
        Msg::Updated(Err(e)) => app.on_update_err(&e),
        Msg::Started { pane, result } => app.on_started(&pane, result),
        Msg::Opened { pane: id, attempt, addr, cols, rows, result } => match result {
            Ok(stream) if app.on_opened(&id, attempt, Ok((addr, cols, rows))) => {
                let (cmd, cmds) = mpsc::unbounded_channel();
                // The focus event of a pane that was attached just now.
                let _ = cmd.send(PaneCmd::Focus(app.focused_pane().as_deref() == Some(id.as_str())));
                let task = tokio::spawn(pane_task(id.clone(), attempt, *stream, cmds, out_tx.clone()));
                handles.insert(id, Handle { attempt, cmd, task });
            }
            // The person moved on meanwhile.
            Ok(stream) => {
                tokio::spawn(stream.close());
            }
            Err(e) => {
                app.on_opened(&id, attempt, Err(e));
            }
        },
        Msg::Preview { addr, result } => app.on_preview(&addr, result),
        Msg::AgentAction { addr, what, result } => app.on_agent_action(&addr, what, result),
        Msg::GitStatus(map) => app.git_info = map,
        Msg::Workflows(Ok(doc)) => notify::alert_all(app.on_workflows(doc)),
        Msg::Workflows(Err(e)) => tracing::debug!("load workflows: {e}"),
        Msg::WorkflowDone { workspace, result } => notify::alert_all(app.on_workflow_done(&workspace, result)),
        Msg::Flash { msg, error } => {
            if error {
                app.flash_error(&msg);
            } else {
                app.flash_info(&msg);
            }
        }
    }
}

/// Snapshot of active floating UI layers so closing, swapping, or shrinking any
/// one triggers a full repaint even while another stays open.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct OverlayState {
    drawer: bool,
    bottom: bool,
    prefix: bool,
    dialog_kind: u8,
    dialog_fields: usize,
}

fn overlay_state(app: &WsApp) -> OverlayState {
    let (dialog_kind, dialog_fields) = match &app.dialog {
        None => (0, 0),
        Some(crate::ws_app::Dialog::Help(_)) => (1, 0),
        Some(crate::ws_app::Dialog::Form(f)) => (2, f.fields.len()),
        Some(crate::ws_app::Dialog::Confirm { .. }) => (3, 0),
        Some(crate::ws_app::Dialog::Theme { .. }) => (4, 0),
        Some(crate::ws_app::Dialog::Inbox(_)) => (5, 0),
        Some(crate::ws_app::Dialog::Workflow(_)) => (6, 0),
    };
    OverlayState {
        drawer: app.sidebar_rail && !app.sidebar_hidden && app.focus == crate::ws_app::Focus::Sidebar,
        bottom: ws_ui::show_bottom(app),
        prefix: app.armed && app.dialog.is_none(),
        dialog_kind,
        dialog_fields,
    }
}

fn overlay_closed(prev: OverlayState, cur: OverlayState) -> bool {
    (prev.drawer && !cur.drawer)
        || (prev.bottom && !cur.bottom)
        || (prev.prefix && !cur.prefix)
        || (prev.dialog_kind != 0 && (cur.dialog_kind != prev.dialog_kind || cur.dialog_fields < prev.dialog_fields))
}

/// Build one frame into `term`'s byte buffer and flush it to `out` in one write:
/// hide cursor before any cell moves, paint the diff, then move the cursor to
/// its target and show it (if requested), all wrapped in DEC mode 2026.
fn render_frame_to<F>(term: &mut Term, full_repaint: &mut bool, out: &mut impl Write, render: F) -> Result<()>
where
    F: FnOnce(&mut ratatui::Frame),
{
    let b = term.backend_mut();
    b.buf.borrow_mut().clear();
    b.want_cursor = false;
    crossterm::queue!(&mut b.inner, BeginSynchronizedUpdate, Hide)?;
    let res = (|| -> Result<()> {
        term.autoresize()?;
        let cols = term.current_buffer_mut().area.width;
        term.backend_mut().cols = cols;
        if *full_repaint {
            invalidate_screen(term);
            *full_repaint = false;
        }
        term.draw(render)?;
        Ok(())
    })();
    let b = term.backend_mut();
    let _ = crossterm::queue!(&mut b.inner, EndSynchronizedUpdate);
    let mut bytes = b.buf.borrow_mut();
    out.write_all(&bytes)?;
    out.flush()?;
    bytes.clear();
    res
}

/// Paint one frame to the outer terminal in a single write, keeping the cursor
/// hidden while cells repaint so it never flashes over spinners or borders.
fn paint_frame(term: &mut Term, app: &WsApp, theme: &Theme, full_repaint: &mut bool) -> Result<()> {
    let mut out = std::io::stdout().lock();
    render_frame_to(term, full_repaint, &mut out, |f| ws_ui::draw(f, app, theme))
}

/// Make the next draw rewrite every cell in place, wiping stale cells without
/// a screen clear: `CSI 2J` + redraw showed as a blank flash wherever the
/// terminal paints mid-frame (ConPTY ignores mode 2026 on many Windows builds).
/// No real cell carries every modifier, so each one differs from the marked
/// back buffer. (Not `term.clear()`: it queries the cursor on stdin and races
/// `EventStream`.)
fn invalidate_screen<B: ratatui::backend::Backend>(term: &mut ratatui::Terminal<B>) {
    // swap_buffers resets the buffer it leaves, so this marks the back buffer and returns.
    term.swap_buffers();
    for cell in &mut term.current_buffer_mut().content {
        cell.reset();
        cell.modifier = Modifier::all();
    }
    term.swap_buffers();
}

/// Most chunks taken off the stream queue in one pass of the loop.
const STREAM_BATCH: usize = 32;

/// A pane's output reaches its screen (if the pane's task is still the
/// current one). True when that changed something on screen.
fn on_stream_out(app: &mut WsApp, handles: &mut HashMap<String, Handle>, o: StreamOut) -> bool {
    let StreamOut { pane, attempt, msg } = o;
    if handles.get(&pane).is_none_or(|h| h.attempt != attempt) {
        return false;
    }
    if matches!(msg, StreamMsg::Closed(_)) {
        handles.remove(&pane);
    }
    app.on_stream(&pane, msg)
}

/// Type into the focused pane's program.
fn send_input(handles: &HashMap<String, Handle>, app: &WsApp, bytes: Vec<u8>) {
    if let Some(h) = app.focused_pane().and_then(|id| handles.get(&id)) {
        let _ = h.cmd.send(PaneCmd::Input(bytes));
    }
}

/// End a pane's program and remove its terminal from hc. A just-killed
/// terminal may take a moment before it can be removed.
pub async fn kill_and_remove(c: &Client, addr: &str) {
    let _ = c.kill(addr).await;
    for _ in 0..10 {
        match c.rm(addr).await {
            Ok(_) => return,
            Err(e) if e.is_kind(ErrorKind::NotFound) => return,
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// Start a terminal and record its address in the workspace document.
async fn run_and_record(
    c: &Client,
    pane: &str,
    params: &hc_client::RunParams,
    tx: &mpsc::UnboundedSender<Msg>,
) -> Result<String, hc_client::Error> {
    let t = c.run(params).await?;
    let op = WsOp::SetTerminal { pane: pane.to_string(), terminal: Some(t.address.clone()) };
    match workspace::update(c, &[op]).await {
        Ok(doc) => {
            let _ = tx.send(Msg::Doc(Ok(doc)));
        }
        Err(e) => tracing::warn!("could not record terminal {}: {e}", t.address),
    }
    Ok(t.address)
}

/// Start a terminal for a pane that is not on screen and record it. The
/// document update goes to the loop before `Started`, so the pane already
/// has its address when the start counts as done.
async fn start_pane(c: Client, pane: String, params: hc_client::RunParams, tx: mpsc::UnboundedSender<Msg>) {
    let result = run_and_record(&c, &pane, &params, &tx).await.map_err(|e| e.to_string());
    let _ = tx.send(Msg::Started { pane, result });
}

/// Start the pane's terminal if needed (recording it in the document), then
/// attach to it as a viewer of the pane's size.
async fn open_pane(c: Client, path: PathBuf, plan: Plan, attempt: u64, size: (u16, u16), tx: mpsc::UnboundedSender<Msg>) {
    let pane = plan.pane().to_string();
    let fail = |e: String| Msg::Opened { pane: pane.clone(), attempt, addr: String::new(), cols: 0, rows: 0, result: Err(e) };
    let addr = match plan {
        Plan::Attach { addr, .. } => addr,
        // Nothing to attach to; the app never asks for this.
        Plan::Ended { .. } => return,
        Plan::Start { pane, params } => match run_and_record(&c, &pane, &params, &tx).await {
            Ok(addr) => addr,
            Err(e) => {
                let _ = tx.send(fail(format!("can't start a terminal: {e}")));
                return;
            }
        },
    };
    let mut params = AttachParams::new(addr.clone(), size.0, size.1);
    // The history lands above the screen, so a reattached pane scrolls back too.
    params.history = config::get().workspace.scrollback;
    let result = AttachStream::open_at(&path, &params).await.map(Box::new).map_err(|e| e.to_string());
    let _ = tx.send(Msg::Opened { pane: pane.clone(), attempt, addr, cols: size.0, rows: size.1, result });
}

/// Start a new workflow run in `workspace` and launch stage 0 (reusing the focused pane if stage 0 has no command).
async fn workflow_start(
    c: Client,
    driver: String,
    workspace: String,
    task: String,
    spec: WorkflowSpec,
    reuse_pane: Option<(String, String, String)>,
    tx: mpsc::UnboundedSender<Msg>,
) -> Result<WorkflowDoc, String> {
    spec.validate()?;
    let ws_doc = workspace::load(&c).await?;
    let (_, w) = ws_doc.workspace(&workspace).ok_or_else(|| "workspace no longer exists".to_string())?;
    let run_id = new_id("r");
    let run_dir = std::path::Path::new(&w.folder).join(".hiero").join("runs").join(&run_id);
    let reuse_focused = spec.stages[0].is_agent() && spec.stages[0].command.trim().is_empty();
    let (tab, agent_pane, agent_terminal) = if reuse_focused {
        let Some((tab, pane, addr)) = reuse_pane else {
            return Err(format!(
                "stage \"{}\" has no command — focus a live agent pane first, or set a command",
                spec.stages[0].name
            ));
        };
        (tab, Some(pane), Some(addr))
    } else {
        (String::new(), None, None)
    };
    let mut run = WorkflowRun {
        id: run_id,
        workspace: workspace.clone(),
        tab,
        task,
        run_dir: run_dir.to_string_lossy().into_owned(),
        stages: spec.stages,
        stage: 0,
        pane: None,
        terminal: None,
        agent_pane,
        agent_terminal,
        agent_command: None,
        verify_pane: None,
        start_turn: 0,
        retries: 0,
        attempt: 0,
        last_error: String::new(),
        status: RunStatus::Running,
        driver,
        note: String::new(),
    };
    launch_workflow_stage(&c, &ws_doc, &mut run, 0, !reuse_focused, &tx).await?;
    workflow::update(&c, |doc| {
        doc.runs.insert(workspace.clone(), run.clone());
    })
    .await
}

/// Launch stage `stage_idx` for an existing workflow run (next stage, approved gate, or retry).
async fn workflow_advance(
    c: Client,
    driver: String,
    workspace: String,
    stage_idx: usize,
    retry: bool,
    failed_terminal: Option<String>,
    tx: mpsc::UnboundedSender<Msg>,
) -> Result<WorkflowDoc, String> {
    let wf_doc = workflow::load(&c).await?;
    let mut run = wf_doc.runs.get(&workspace).cloned().ok_or_else(|| "no workflow run found".to_string())?;
    if retry {
        run.retries = run.retries.saturating_add(1);
        run.attempt = run.attempt.saturating_add(1);
        if let Some(addr) = failed_terminal
            && let Ok(read) = c.read(&addr, 40).await
        {
            let lines: Vec<&str> = read.text.lines().filter(|l| !l.trim().is_empty()).collect();
            let start = lines.len().saturating_sub(25);
            run.last_error = lines[start..].join("\n");
        }
    } else {
        run.attempt = 0;
    }
    run.driver = driver;
    run.status = RunStatus::Running;
    run.note.clear();
    let ws_doc = workspace::load(&c).await?;
    launch_workflow_stage(&c, &ws_doc, &mut run, stage_idx, false, &tx).await?;
    workflow::update(&c, |doc| {
        doc.runs.insert(workspace.clone(), run.clone());
    })
    .await
}

/// Run one workflow stage: reuses the live agent pane via `terminal.send` when possible,
/// and reuses a single pane slot for repeated shell verification retries.
async fn launch_workflow_stage(
    c: &Client,
    ws_doc: &WsDoc,
    run: &mut WorkflowRun,
    stage_idx: usize,
    force_new_tab: bool,
    tx: &mpsc::UnboundedSender<Msg>,
) -> Result<(), String> {
    let (project, w) = ws_doc.workspace(&run.workspace).ok_or_else(|| "workspace no longer exists".to_string())?;
    let stage = run.stages.get(stage_idx).ok_or_else(|| format!("missing stage {stage_idx}"))?.clone();
    let stage_cmd = stage.command.trim();

    // Reuse the existing live agent session when this is an agent stage with no command
    // or the same command as the running agent (keeps full conversation context, no new boot).
    if stage.is_agent()
        && let Some(agent_addr) = run.agent_terminal.clone()
        && (stage_cmd.is_empty() || run.agent_command.as_deref() == Some(stage_cmd))
        && let Ok(term) = c.get(&agent_addr).await
        && term.is_live()
    {
        let prompt_file = workflow::write_prompt_file(run, stage_idx, &w.folder)?;
        let msg = format!("Read {prompt_file} and follow it.");
        c.send_with(&agent_addr, &msg, false)
            .await
            .map_err(|e| format!("can't send stage {} to {agent_addr}: {e}", stage.name))?;
        if let Some(pid) = &run.agent_pane
            && ws_doc.pane(pid).is_some()
        {
            let mut ops = vec![WsOp::SetFocus { pane: pid.clone() }];
            // Rename Hiero-spawned agent panes to reflect the current stage; leave user's own pane title alone.
            if run.agent_command.is_some() {
                ops.push(WsOp::RenamePane { pane: pid.clone(), name: Some(format!("{}:{}", stage_idx + 1, stage.name)) });
            }
            if let Ok(doc) = workspace::update(c, &ops).await {
                let _ = tx.send(Msg::Doc(Ok(doc)));
            }
        }
        run.stage = stage_idx;
        run.pane = run.agent_pane.clone();
        run.terminal = Some(agent_addr);
        run.start_turn = term.turn;
        return Ok(());
    }

    let raw_cmd = if !stage_cmd.is_empty() {
        stage_cmd.to_string()
    } else if stage.is_agent()
        && let Some(prev_cmd) = run.agent_command.clone()
    {
        prev_cmd
    } else {
        return Err(format!(
            "stage \"{}\" has no live agent pane to reuse — focus a live agent pane or set a command",
            stage.name
        ));
    };

    let (cmd, prompt_file) = workflow::prepare_stage_command(run, stage_idx, &w.folder, Some(&raw_cmd))?;
    let existing_tab = (!force_new_tab).then(|| w.tabs.iter().find(|t| t.id == run.tab)).flatten();
    let reuse_slot = existing_tab.and_then(|tab| {
        let candidate = if stage.is_agent() { run.agent_pane.as_deref() } else { run.verify_pane.as_deref() };
        candidate.filter(|pid| tab.layout.find(pid).is_some()).map(str::to_string)
    });
    let pane_id = reuse_slot.clone().unwrap_or_else(|| new_id("n"));

    let mut params = hc_client::RunParams::new().cwd(w.folder.clone()).line(cmd.clone());
    params.labels.insert(LABEL_WS.into(), w.id.clone());
    params.labels.insert(LABEL_PANE.into(), pane_id.clone());
    params.labels.insert(LABEL_PROJECT.into(), project.name.clone());
    params.env.extend(project.env.clone());
    params.env.insert(ENV_PANE.into(), pane_id.clone());
    params.env.insert(ENV_WS.into(), w.id.clone());

    let term = c.run(&params).await.map_err(|e| format!("can't start stage {}: {e}", stage.name))?;
    // If an agent command didn't reference {prompt_file}, deliver the prompt via terminal.send.
    if stage.is_agent() && !raw_cmd.contains("{prompt_file}") && !prompt_file.is_empty() {
        let _ = c.send_with(&term.address, &format!("Read {prompt_file} and follow it."), false).await;
    }

    let mut ops = Vec::new();
    let tab_id = if let Some(tab) = existing_tab {
        if reuse_slot.is_none() {
            let anchor = run
                .pane
                .as_deref()
                .filter(|pid| tab.layout.find(pid).is_some())
                .unwrap_or(&tab.focus)
                .to_string();
            ops.push(WsOp::SplitPane { pane: anchor, dir: Dir::Horizontal, new_id: pane_id.clone() });
        } else {
            ops.push(WsOp::SetFocus { pane: pane_id.clone() });
        }
        tab.id.clone()
    } else {
        let id = new_id("t");
        let name = if !w.tabs.iter().any(|t| t.name == "flow") {
            "flow".to_string()
        } else {
            (2..).map(|i| format!("flow {i}")).find(|n| !w.tabs.iter().any(|t| t.name == *n)).unwrap()
        };
        ops.push(WsOp::AddTab { workspace: w.id.clone(), id: id.clone(), name, pane_id: pane_id.clone() });
        id
    };
    ops.push(WsOp::RenamePane { pane: pane_id.clone(), name: Some(format!("{}:{}", stage_idx + 1, stage.name)) });
    ops.push(WsOp::SetCommand { pane: pane_id.clone(), command: Some(cmd) });
    ops.push(WsOp::SetTerminal { pane: pane_id.clone(), terminal: Some(term.address.clone()) });

    match workspace::update(c, &ops).await {
        Ok(doc) => {
            let _ = tx.send(Msg::Doc(Ok(doc)));
        }
        Err(e) => {
            kill_and_remove(c, &term.address).await;
            return Err(e);
        }
    }

    run.tab = tab_id;
    run.stage = stage_idx;
    run.pane = Some(pane_id.clone());
    run.terminal = Some(term.address.clone());
    run.start_turn = term.turn;
    if stage.is_agent() {
        run.agent_pane = Some(pane_id);
        run.agent_terminal = Some(term.address);
        run.agent_command = Some(raw_cmd);
    } else {
        run.verify_pane = Some(pane_id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{FrameBackend, OverlayState, invalidate_screen, overlay_closed, render_frame_to};
    use ratatui::backend::{Backend, TestBackend};
    use ratatui::buffer::Cell;
    use ratatui::layout::Rect;
    use ratatui::{Terminal, TerminalOptions, Viewport};

    #[test]
    fn frame_blanks_wide_continuation_and_repositions_after_non_ascii() {
        let mut term = Terminal::with_options(
            FrameBackend::new(),
            TerminalOptions { viewport: Viewport::Fixed(Rect::new(0, 0, 10, 1)) },
        )
        .unwrap();
        let mut full = false;
        let mut bytes = Vec::new();
        render_frame_to(&mut term, &mut full, &mut bytes, |f| {
            // Wide char '漢' at cols 0..1, narrow non-ASCII '◐' at col 2, ASCII 'a' at col 3.
            f.render_widget("漢◐a", Rect::new(0, 0, 4, 1));
        })
        .unwrap();
        let out = String::from_utf8(bytes).unwrap();
        // Col 1 (1-based 2) must be blanked before printing '漢' at col 0 (1-based 1).
        let blank_col1 = out.find("\x1b[1;2H").expect("pre-blank continuation col 1");
        let wide_col0 = out.find("\x1b[1;1H").expect("move back to col 0 for wide char");
        let wide_glyph = out.find("漢").expect("wide glyph");
        // After narrow non-ASCII '◐' at col 2, col 3 ('a') must get an explicit MoveTo(3, 0).
        let dot = out.find("◐").expect("non-ascii glyph");
        let move_after_dot = out[dot..].find("\x1b[1;4H").expect("explicit MoveTo after non-ascii");
        let a_after_move = out[dot + move_after_dot..].find('a').expect("ascii cell after MoveTo");
        assert!(blank_col1 < wide_col0 && wide_col0 < wide_glyph && wide_glyph < dot && a_after_move > 0, "{out:?}");
    }

    #[test]
    fn overlay_closed_detects_swaps_nested_closes_and_shrinking_forms() {
        let base = OverlayState::default();
        let prefix = OverlayState { bottom: true, prefix: true, ..base };
        let dialog = OverlayState { dialog_kind: 2, dialog_fields: 4, ..base };
        let shrunk = OverlayState { dialog_kind: 2, dialog_fields: 3, ..base };
        let drawer = OverlayState { drawer: true, bottom: true, ..base };
        let drawer_dialog = OverlayState { drawer: true, bottom: true, dialog_kind: 3, ..base };
        let bottom_only = OverlayState { bottom: true, ..base };

        assert!(!overlay_closed(base, prefix));
        assert!(overlay_closed(prefix, dialog), "prefix sheet -> dialog");
        assert!(overlay_closed(drawer_dialog, drawer), "closing dialog over rail drawer");
        assert!(overlay_closed(dialog, shrunk), "form shrinking in place");
        assert!(overlay_closed(bottom_only, base), "bottom overlay bar closing");
    }

    #[test]
    fn frame_hides_cursor_during_paint_and_moves_before_showing() {
        let mut term = Terminal::with_options(
            FrameBackend::new(),
            TerminalOptions { viewport: Viewport::Fixed(Rect::new(0, 0, 10, 4)) },
        )
        .unwrap();
        let mut full = false;
        let mut bytes = Vec::new();
        render_frame_to(&mut term, &mut full, &mut bytes, |f| {
            f.render_widget("⠋", Rect::new(8, 0, 1, 1));
            f.set_cursor_position((2, 3));
        })
        .unwrap();
        let out = String::from_utf8(bytes).unwrap();
        let sync_on = out.find("\x1b[?2026h").expect("begin sync");
        let hide = out.find("\x1b[?25l").expect("hide cursor before paint");
        let spinner = out.find("⠋").expect("spinner cell");
        let move_cur = out.find("\x1b[4;3H").expect("move cursor to (2,3) 1-based");
        let show = out.find("\x1b[?25h").expect("show cursor after move");
        let sync_off = out.find("\x1b[?2026l").expect("end sync");
        assert!(sync_on < hide && hide < spinner && spinner < move_cur && move_cur < show && show < sync_off, "{out:?}");

        // A frame with no cursor leaves it hidden (no Show emitted).
        let mut bytes = Vec::new();
        render_frame_to(&mut term, &mut full, &mut bytes, |f| {
            f.render_widget("⠙", Rect::new(8, 0, 1, 1));
        })
        .unwrap();
        let out = String::from_utf8(bytes).unwrap();
        assert!(out.contains("\x1b[?25l") && !out.contains("\x1b[?25h"), "{out:?}");
    }

    #[test]
    fn invalidate_screen_rewrites_stale_cells_including_blanks() {
        let mut term = ratatui::Terminal::new(TestBackend::new(3, 1)).unwrap();
        term.draw(|f| f.render_widget("a", f.area())).unwrap();
        // The terminal shows junk ratatui doesn't know about, over text and over a blank.
        let junk = Cell::new("x");
        term.backend_mut().draw([(0, 0, &junk), (2, 0, &junk)].into_iter()).unwrap();
        term.draw(|f| f.render_widget("a", f.area())).unwrap();
        term.backend().assert_buffer_lines(["x x"]);
        invalidate_screen(&mut term);
        term.draw(|f| f.render_widget("a", f.area())).unwrap();
        term.backend().assert_buffer_lines(["a  "]);
    }
}
