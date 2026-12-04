//! Global Agent Cockpit Inbox (`ctrl+b i`): priority-sorted agent list,
//! live output preview, quick reply, and triage actions.

use super::*;

/// One agent row in the global Agent Inbox (`ctrl+b i`).
#[derive(Debug, Clone)]
pub struct InboxEntry {
    pub addr: String,
    /// `Some((ws_id, tab_idx, pane_id))` when this terminal belongs to a Hiero pane.
    pub location: Option<(String, usize, String)>,
    pub project_name: String,
    pub workspace_name: String,
    pub pane_label: String,
    pub state: AgentState,
    pub status: Option<Status>,
    pub status_ms: Option<u64>,
    pub turn: u64,
}

/// State of the global Agent Inbox modal (`ctrl+b i`).
pub struct InboxState {
    pub cursor: usize,
    /// When true, include live terminals that haven't reported a status or live outside Hiero.
    pub show_all: bool,
    /// Address whose preview was last requested.
    pub preview_addr: Option<String>,
    /// `None` while loading, `Some(Ok(text))` or `Some(Err(err))` once fetched.
    pub preview: Option<Result<String, String>>,
    /// Inline quick-reply input (`Some` while typing a reply).
    pub reply: Option<TextInput>,
    /// Transient inline feedback `(message, is_error)` inside the modal.
    pub note: Option<(String, bool)>,
}

impl InboxState {
    /// Move the cursor to `next`, clear any transient note, and return the address
    /// to fetch a preview for if the target changed.
    fn select(&mut self, entries: &[InboxEntry], next: usize) -> Option<String> {
        self.cursor = next;
        self.note = None;
        let addr = entries.get(next)?.addr.clone();
        if self.preview_addr.as_deref() == Some(addr.as_str()) {
            return None;
        }
        self.preview_addr = Some(addr.clone());
        self.preview = None;
        Some(addr)
    }
}

impl WsApp {
    pub fn open_inbox(&mut self) {
        let mut show_all = false;
        let mut entries = self.inbox_entries(false);
        if entries.is_empty() {
            let all = self.inbox_entries(true);
            if !all.is_empty() {
                show_all = true;
                entries = all;
            }
        }
        let preview_addr = entries.first().map(|e| e.addr.clone());
        if let Some(addr) = &preview_addr {
            self.actions.push(Action::ReadPreview { addr: addr.clone(), lines: 24 });
        }
        self.dialog = Some(Dialog::Inbox(InboxState {
            cursor: 0,
            show_all,
            preview_addr,
            preview: None,
            reply: None,
            note: None,
        }));
    }

    /// Build the priority-sorted list of agents for the global Agent Inbox.
    ///
    /// By default (`include_all == false`) lists every live terminal that has reported
    /// an agent status (OSC 7501). When `include_all == true`, also includes all other
    /// live terminals (both managed shells and unmanaged/child `herdr-core` terminals).
    pub fn inbox_entries(&self, include_all: bool) -> Vec<InboxEntry> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<InboxEntry> = Vec::new();

        for p in &self.doc.projects {
            for w in &p.workspaces {
                for (tab_idx, tab) in w.tabs.iter().enumerate() {
                    for pane in tab.all_panes() {
                        let Some(t) = self.pane_terminal(&pane.id) else {
                            continue;
                        };
                        seen.insert(t.address.clone());
                        if !include_all && t.status.is_none() {
                            continue;
                        }
                        let pane_label = pane
                            .name
                            .as_deref()
                            .or(pane.command.as_deref())
                            .unwrap_or("shell")
                            .to_string();
                        out.push(InboxEntry {
                            addr: t.address.clone(),
                            location: Some((w.id.clone(), tab_idx, pane.id.clone())),
                            project_name: p.name.clone(),
                            workspace_name: w.name.clone(),
                            pane_label,
                            state: t.agent_state(),
                            status: t.status.clone(),
                            status_ms: t.status_ms,
                            turn: t.turn,
                        });
                    }
                }
            }
        }

        // Unmanaged / child live terminals in herdr-core (e.g. spawned via `hc run` or sub-agents).
        for (addr, t) in &self.set.terminals {
            if !t.is_live() || seen.contains(addr) || self.self_addr.as_deref() == Some(addr.as_str()) {
                continue;
            }
            if !include_all && t.status.is_none() {
                continue;
            }
            let pane_label = t
                .name
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| t.argv.first().cloned())
                .unwrap_or_else(|| "terminal".into());
            let ws_name = t
                .parent
                .as_deref()
                .map(|p| format!("child of {p}"))
                .unwrap_or_else(|| "unmanaged".into());
            out.push(InboxEntry {
                addr: addr.clone(),
                location: None,
                project_name: "herdr-core".into(),
                workspace_name: ws_name,
                pane_label,
                state: t.agent_state(),
                status: t.status.clone(),
                status_ms: t.status_ms,
                turn: t.turn,
            });
        }

        out.sort_by(|a, b| {
            a.state
                .cmp(&b.state)
                .then_with(|| b.status_ms.unwrap_or(0).cmp(&a.status_ms.unwrap_or(0)))
                .then_with(|| a.project_name.cmp(&b.project_name))
                .then_with(|| a.workspace_name.cmp(&b.workspace_name))
                .then_with(|| a.addr.cmp(&b.addr))
        });
        out
    }

    /// Re-fetch the selected terminal's preview on the 1s tick while Inbox is open,
    /// without clearing the existing text so there is no flicker.
    pub(super) fn refresh_inbox_preview(&mut self) {
        let Some(Dialog::Inbox(inbox)) = &self.dialog else { return };
        let entries = self.inbox_entries(inbox.show_all);
        let addr = entries
            .get(inbox.cursor.min(entries.len().saturating_sub(1)))
            .map(|e| e.addr.clone());
        if let Some(addr) = addr {
            if let Some(Dialog::Inbox(inbox)) = &mut self.dialog {
                inbox.preview_addr = Some(addr.clone());
            }
            self.actions.push(Action::ReadPreview { addr, lines: 24 });
        }
    }

    /// Adopt an unmanaged/child `herdr-core` terminal into a new split or tab of the active workspace.
    fn adopt_terminal(&mut self, entry: &InboxEntry, as_tab: bool) -> Result<(), String> {
        if entry.location.is_some() {
            return Err(format!("{} is already attached to a Hiero pane", entry.addr));
        }
        let Some((w, _)) = self.active() else {
            return Err("open a workspace first".into());
        };
        let ws_id = w.id.clone();
        let pane_id = new_id("n");
        let mut ops = if as_tab {
            let tab_name = Self::free_tab_name(w, &entry.pane_label);
            vec![WsOp::AddTab { workspace: ws_id, id: new_id("t"), name: tab_name, pane_id: pane_id.clone() }]
        } else {
            let Some(focused) = self.focused_pane() else {
                return Err("open a workspace first".into());
            };
            vec![WsOp::SplitPane { pane: focused, dir: Dir::Horizontal, new_id: pane_id.clone() }]
        };
        if !entry.pane_label.trim().is_empty() {
            ops.push(WsOp::RenamePane { pane: pane_id.clone(), name: Some(entry.pane_label.clone()) });
        }
        ops.push(WsOp::SetTerminal { pane: pane_id, terminal: Some(entry.addr.clone()) });
        self.focus = Focus::Workspace;
        self.zoom = None;
        self.edit_all(ops);
        Ok(())
    }

    /// Receive a terminal preview fetch result for the Agent Inbox.
    pub fn on_preview(&mut self, addr: &str, result: Result<String, String>) {
        if let Some(Dialog::Inbox(inbox)) = &mut self.dialog
            && inbox.preview_addr.as_deref() == Some(addr)
        {
            inbox.preview = Some(result);
        }
    }

    /// Receive the result of an inline Agent Inbox action (reply / keys / interrupt).
    pub fn on_agent_action(&mut self, addr: &str, what: &str, result: Result<(), String>) {
        match result {
            Ok(()) => {
                let msg = format!("{what} → {addr}");
                if let Some(Dialog::Inbox(inbox)) = &mut self.dialog {
                    inbox.note = Some((msg, false));
                    if inbox.preview_addr.as_deref() == Some(addr) {
                        self.actions.push(Action::ReadPreview { addr: addr.to_string(), lines: 24 });
                    }
                } else {
                    self.flash_info(&msg);
                }
            }
            Err(e) => {
                let msg = format!("{what} failed ({addr}): {e}");
                if let Some(Dialog::Inbox(inbox)) = &mut self.dialog {
                    inbox.note = Some((msg, true));
                } else {
                    self.flash_error(&msg);
                }
            }
        }
    }

    pub(super) fn inbox_key(&mut self, k: KeyEvent) {
        let Some(Dialog::Inbox(mut inbox)) = self.dialog.take() else {
            return;
        };
        let entries = self.inbox_entries(inbox.show_all);
        if inbox.reply.is_some() {
            self.inbox_reply_key(&mut inbox, &entries, k);
            self.dialog = Some(Dialog::Inbox(inbox));
            return;
        }

        if !entries.is_empty() && inbox.cursor >= entries.len() {
            inbox.cursor = entries.len() - 1;
        }
        let selected = entries.get(inbox.cursor);
        let mut keep_open = true;

        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => keep_open = false,
            KeyCode::Char('K') | KeyCode::Char('c')
                if k.code == KeyCode::Char('K') || k.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                if let Some(e) = selected {
                    inbox.note = Some((format!("interrupting {}…", e.addr), false));
                    self.actions.push(Action::Interrupt { addr: e.addr.clone() });
                }
            }
            KeyCode::Char('j') | KeyCode::Down if !entries.is_empty() => {
                let next = (inbox.cursor + 1) % entries.len();
                if let Some(addr) = inbox.select(&entries, next) {
                    self.actions.push(Action::ReadPreview { addr, lines: 24 });
                }
            }
            KeyCode::Char('k') | KeyCode::Up if !entries.is_empty() => {
                let next = (inbox.cursor + entries.len() - 1) % entries.len();
                if let Some(addr) = inbox.select(&entries, next) {
                    self.actions.push(Action::ReadPreview { addr, lines: 24 });
                }
            }
            KeyCode::Char('g') | KeyCode::Home if !entries.is_empty() => {
                if let Some(addr) = inbox.select(&entries, 0) {
                    self.actions.push(Action::ReadPreview { addr, lines: 24 });
                }
            }
            KeyCode::Char('G') | KeyCode::End if !entries.is_empty() => {
                if let Some(addr) = inbox.select(&entries, entries.len() - 1) {
                    self.actions.push(Action::ReadPreview { addr, lines: 24 });
                }
            }
            KeyCode::Enter => {
                if let Some(e) = selected {
                    if let Some((ws_id, tab_idx, pane_id)) = &e.location {
                        self.jump_to_pane(ws_id, *tab_idx, pane_id);
                        keep_open = false;
                    } else {
                        inbox.note = Some((format!("{} is unmanaged — press p (split) or t (tab) to adopt", e.addr), true));
                    }
                }
            }
            KeyCode::Char('p' | 't') => {
                if let Some(e) = selected {
                    let as_tab = k.code == KeyCode::Char('t');
                    match self.adopt_terminal(e, as_tab) {
                        Ok(()) => keep_open = false,
                        Err(msg) => inbox.note = Some((msg, true)),
                    }
                }
            }
            KeyCode::Char('s' | '/') => {
                if selected.is_some() {
                    inbox.reply = Some(TextInput::new(""));
                    inbox.note = None;
                }
            }
            KeyCode::Char('y') => {
                if let Some(e) = selected {
                    inbox.note = Some((format!("approving (y) → {}…", e.addr), false));
                    self.actions.push(Action::SendKeys {
                        addr: e.addr.clone(),
                        keys: vec!["y".into(), "enter".into()],
                    });
                }
            }
            KeyCode::Char('n') => {
                if let Some(e) = selected {
                    inbox.note = Some((format!("denying (n) → {}…", e.addr), false));
                    self.actions.push(Action::SendKeys {
                        addr: e.addr.clone(),
                        keys: vec!["n".into(), "enter".into()],
                    });
                }
            }
            KeyCode::Char('r') => {
                if let Some(e) = selected {
                    inbox.preview_addr = Some(e.addr.clone());
                    inbox.preview = None;
                    inbox.note = None;
                    self.actions.push(Action::ReadPreview { addr: e.addr.clone(), lines: 24 });
                }
            }
            KeyCode::Char('u' | 'a') => {
                inbox.show_all = !inbox.show_all;
                inbox.cursor = 0;
                inbox.note = None;
                inbox.preview = None;
                inbox.preview_addr = None;
                let next_entries = self.inbox_entries(inbox.show_all);
                if let Some(first) = next_entries.first() {
                    inbox.preview_addr = Some(first.addr.clone());
                    self.actions.push(Action::ReadPreview { addr: first.addr.clone(), lines: 24 });
                }
            }
            _ => {}
        }

        if keep_open {
            self.dialog = Some(Dialog::Inbox(inbox));
        }
    }

    fn inbox_reply_key(&mut self, inbox: &mut InboxState, entries: &[InboxEntry], k: KeyEvent) {
        match k.code {
            KeyCode::Esc => inbox.reply = None,
            KeyCode::Enter => {
                let text = inbox.reply.as_ref().map(|r| r.value().trim().to_string()).unwrap_or_default();
                inbox.reply = None;
                if !text.is_empty()
                    && let Some(entry) = entries.get(inbox.cursor.min(entries.len().saturating_sub(1)))
                {
                    inbox.note = Some((format!("sending reply → {}…", entry.addr), false));
                    self.actions.push(Action::SendText { addr: entry.addr.clone(), text, force: true });
                }
            }
            _ => {
                if let Some(input) = &mut inbox.reply {
                    input.handle(k);
                }
            }
        }
    }
}
