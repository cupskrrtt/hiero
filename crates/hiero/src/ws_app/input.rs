//! Keyboard dispatch, prefix commands, sidebar navigation, and tab/split actions.

use super::*;

impl WsApp {
    // ---- keys -----------------------------------------------------------------

    /// Handle a key; returns what to type into the pane's program, if anything.
    pub fn on_key(&mut self, k: KeyEvent) -> Option<Out> {
        let out = self.key(k);
        self.sync();
        out
    }

    pub(super) fn key(&mut self, k: KeyEvent) -> Option<Out> {
        if self.dialog.is_some() {
            self.dialog_key(k);
            return None;
        }
        if self.armed {
            self.armed = false;
            return self.prefix_command(k);
        }
        if self.prefix.matches(&k) {
            self.armed = true;
            return None;
        }
        match self.focus {
            Focus::Sidebar => {
                self.sidebar_key(k);
                None
            }
            Focus::Workspace => self.workspace_key(k),
        }
    }

    /// Pasted text: into a dialog field, or back to the caller for the pane.
    pub fn on_paste(&mut self, text: &str) -> Option<String> {
        let to_pane = self.focus == Focus::Workspace && !self.armed && self.copy.is_none() && self.pane_live();
        match &mut self.dialog {
            Some(Dialog::Form(f)) => {
                f.fields[f.focus].input.insert_str(text);
                f.error = None;
                None
            }
            Some(Dialog::Inbox(inbox)) => {
                if let Some(input) = &mut inbox.reply {
                    input.insert_str(text);
                }
                None
            }
            Some(_) => None,
            None => to_pane.then(|| text.to_string()),
        }
    }


    pub(super) fn prefix_command(&mut self, k: KeyEvent) -> Option<Out> {
        if self.prefix.matches(&k) {
            return self.pane_live().then(|| Out::Bytes(vec![self.prefix.byte()]));
        }
        match k.code {
            KeyCode::Char('w') => {
                if self.focus == Focus::Sidebar {
                    self.focus = Focus::Workspace;
                } else {
                    self.focus = Focus::Sidebar;
                    // Asking for the sidebar shows it.
                    if self.sidebar_hidden {
                        self.toggle_sidebar();
                    }
                }
            }
            KeyCode::Char('b') => self.toggle_sidebar(),
            KeyCode::Char('m') => self.toggle_rail(),
            KeyCode::Char('<') => self.resize_sidebar(false),
            KeyCode::Char('>') => self.resize_sidebar(true),
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.dialog = Some(Dialog::Help(0)),
            KeyCode::Char('n') => self.add_workspace_form(),
            KeyCode::Char('N') => self.add_project_form(),
            KeyCode::Char('a') => self.jump_attention(),
            KeyCode::Char('i') => self.open_inbox(),
            KeyCode::Char('C') => self.theme_picker(),
            KeyCode::Char('e') => self.env_form(),
            KeyCode::Char('t') => self.new_tab(None),
            KeyCode::Char('T') => self.command_form(),
            KeyCode::Char('v') => self.split(Dir::Horizontal, None),
            KeyCode::Char('s') => self.split(Dir::Vertical, None),
            KeyCode::Char('V') => self.split_form(Dir::Horizontal),
            KeyCode::Char('S') => self.split_form(Dir::Vertical),
            KeyCode::Char('h') | KeyCode::Left => self.move_focus(Nav::Left),
            KeyCode::Char('j') | KeyCode::Down => self.move_focus(Nav::Down),
            KeyCode::Char('k') | KeyCode::Up => self.move_focus(Nav::Up),
            KeyCode::Char('l') if k.modifiers.contains(KeyModifiers::CONTROL) => self.redraw_all(),
            KeyCode::Char('l') | KeyCode::Right => self.move_focus(Nav::Right),
            KeyCode::Char('H') => self.resize_focused(Dir::Horizontal, -RESIZE_STEP),
            KeyCode::Char('L') => self.resize_focused(Dir::Horizontal, RESIZE_STEP),
            KeyCode::Char('K') => self.resize_focused(Dir::Vertical, -RESIZE_STEP),
            KeyCode::Char('J') => self.resize_focused(Dir::Vertical, RESIZE_STEP),
            KeyCode::Char(c @ '1'..='9') => self.go_tab(Some(c as usize - '1' as usize), 0),
            KeyCode::Char('[') => self.go_tab(None, -1),
            KeyCode::Char(']') => self.go_tab(None, 1),
            KeyCode::Char('r') => self.rename_tab_form(),
            KeyCode::Char('R') => self.rename_pane_form(),
            KeyCode::Char('x') => self.close_pane_confirm(),
            KeyCode::Char('X') => self.close_tab_confirm(),
            KeyCode::Char('z') => self.toggle_zoom(),
            KeyCode::Char('c') | KeyCode::PageUp => {
                let Some(id) = self.focused_pane() else {
                    self.flash_error("open a workspace first");
                    return None;
                };
                self.focus = Focus::Workspace;
                if !self.enter_copy(&id) {
                    self.flash_error("nothing to scroll in this pane yet");
                } else if k.code == KeyCode::PageUp {
                    self.copy_key(KeyEvent::from(KeyCode::PageUp));
                }
            }
            _ => {} // Esc and anything unknown cancel
        }
        None
    }

    pub(super) fn workspace_key(&mut self, k: KeyEvent) -> Option<Out> {
        let id = self.focused_pane()?;
        if self.copy_of(&id).is_some() {
            self.copy_key(k);
            return None;
        }
        let slot = self.slots.get(&id)?;
        let ended = slot.view.as_ref().is_some_and(|v| v.ended.is_some());
        if (ended || slot.error.is_some() || slot.idle) && k.code == KeyCode::Enter {
            // A fresh shell where the program ended; a plain retry after a
            // failed attach, or the first start of a pane left alone.
            self.restart(&id, ended, true);
            return None;
        }
        self.pane_live().then_some(Out::Key(k))
    }

    // ---- tabs and splits ----------------------------------------------------

    /// The open workspace, or a hint when there is none.
    pub(super) fn need_workspace(&mut self) -> Option<String> {
        let id = self.active().map(|(w, _)| w.id.clone());
        if id.is_none() {
            self.flash_error("open a workspace first");
        }
        id
    }

    /// A tab name that is free in the workspace: `base`, `base 2`, `base 3`…
    pub(super) fn free_tab_name(w: &Workspace, base: &str) -> String {
        let taken = |n: &str| w.tabs.iter().any(|t| t.name == n);
        if !taken(base) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base} {i}")).find(|n| !taken(n)).unwrap()
    }

    /// The tab's name for a command: its program (`nvim .` is `nvim`).
    pub(super) fn tab_base(command: Option<&str>) -> String {
        let prog = command.and_then(|c| c.split_whitespace().next()).map(paths::program_name);
        prog.filter(|p| !p.is_empty()).unwrap_or("shell").to_string()
    }

    /// The ops for a new tab running `command` (a shell when empty).
    pub(super) fn new_tab_ops(&self, workspace: &str, command: Option<String>) -> Option<Vec<WsOp>> {
        let (_, w) = self.doc.workspace(workspace)?;
        let pane_id = new_id("n");
        let mut ops = vec![WsOp::AddTab {
            workspace: workspace.to_string(),
            id: new_id("t"),
            name: Self::free_tab_name(w, &Self::tab_base(command.as_deref())),
            pane_id: pane_id.clone(),
        }];
        if command.is_some() {
            ops.push(WsOp::SetCommand { pane: pane_id, command });
        }
        Some(ops)
    }

    pub(super) fn new_tab(&mut self, command: Option<String>) {
        let Some(ws) = self.need_workspace() else { return };
        if let Some(ops) = self.new_tab_ops(&ws, command) {
            self.actions.push(Action::Update(ops));
        }
    }

    pub(super) fn split_ops(&self, pane: &str, dir: Dir, command: Option<String>) -> Vec<WsOp> {
        let new_id = new_id("n");
        let mut ops = vec![WsOp::SplitPane { pane: pane.to_string(), dir, new_id: new_id.clone() }];
        if command.is_some() {
            ops.push(WsOp::SetCommand { pane: new_id, command });
        }
        ops
    }

    pub(super) fn split(&mut self, dir: Dir, command: Option<String>) {
        if self.need_workspace().is_none() {
            return;
        }
        let Some(pane) = self.focused_pane() else { return };
        self.zoom = None;
        let ops = self.split_ops(&pane, dir, command);
        self.actions.push(Action::Update(ops));
    }

    pub(super) fn command_form(&mut self) {
        let Some(workspace) = self.need_workspace() else { return };
        self.dialog = Some(Dialog::Form(Form {
            kind: FormKind::NewTab { workspace },
            title: "new tab: command (empty = shell)".into(),
            fields: vec![Self::field_hint("command", "e.g. nvim . or claude --continue", "")],
            focus: 0,
            error: None,
        }));
    }

    pub(super) fn split_form(&mut self, dir: Dir) {
        if self.need_workspace().is_none() {
            return;
        }
        let Some(pane) = self.focused_pane() else { return };
        let side = if dir == Dir::Horizontal { "side by side" } else { "stacked" };
        self.dialog = Some(Dialog::Form(Form {
            kind: FormKind::NewSplit { pane, dir },
            title: format!("split {side}: command (empty = shell)"),
            fields: vec![Self::field_hint("command", "e.g. nvim . or claude --continue", "")],
            focus: 0,
            error: None,
        }));
    }

    pub(super) fn move_focus(&mut self, nav: Nav) {
        let Some((_, tab)) = self.active() else { return };
        let Some(from) = self.focused_pane() else { return };
        // Move by the real layout, so leave a zoom first.
        let rects = workspace::rects(&tab.layout, self.panes_area);
        self.zoom = None;
        if let Some(pane) = neighbor(&rects, &from, nav) {
            self.edit(WsOp::SetFocus { pane });
        }
    }

    pub(super) fn resize_focused(&mut self, dir: Dir, delta: i16) {
        let Some((_, tab)) = self.active() else { return };
        let Some(pane) = self.focused_pane() else { return };
        let tab = tab.id.clone();
        self.zoom = None;
        self.edit(WsOp::ResizePane { tab, pane, dir, delta });
    }

    /// Switch to tab `index`, or step from the current one by `step` (wrapping).
    pub(super) fn go_tab(&mut self, index: Option<usize>, step: i32) {
        let Some((w, _)) = self.active() else { return };
        let n = w.tabs.len();
        let to = match index {
            Some(i) if i < n => i,
            Some(i) => return self.flash_error(&format!("no tab {}", i + 1)),
            None => (w.active_tab as i32 + step).rem_euclid(n as i32) as usize,
        };
        if to != w.active_tab {
            let workspace = w.id.clone();
            self.edit(WsOp::SetActiveTab { workspace, index: to });
        }
    }

    pub(super) fn toggle_zoom(&mut self) {
        let Some((_, t)) = self.active() else { return };
        let id = t.id.clone();
        self.zoom = if self.zoom.as_deref() == Some(id.as_str()) { None } else { Some(id) };
    }

    /// Jump to the next workspace needing attention (wrapping around), and
    /// switch to its attention tab if it has one.
    pub(super) fn jump_attention(&mut self) {
        let list: Vec<(String, Option<usize>)> = self
            .doc
            .projects
            .iter()
            .flat_map(|p| &p.workspaces)
            .filter(|w| workspace::workspace_status(w, &self.set) == WsStatus::Attention)
            .map(|w| {
                let tab = w.tabs.iter().position(|t| workspace::tab_status(t, &self.set) == WsStatus::Attention);
                (w.id.clone(), tab)
            })
            .collect();
        if list.is_empty() {
            self.flash_info("no workspace needs attention");
            return;
        }
        let next = self
            .open
            .as_deref()
            .and_then(|cur| list.iter().position(|(id, _)| id == cur))
            .map(|i| (i + 1) % list.len())
            .unwrap_or(0);
        let (ws_id, tab_idx) = &list[next];
        self.sel = ws_id.clone();
        self.open_workspace(ws_id);
        self.focus = Focus::Workspace;
        if let Some(idx) = *tab_idx
            && self.doc.workspace(ws_id).is_some_and(|(_, w)| w.active_tab != idx)
        {
            self.edit(WsOp::SetActiveTab { workspace: ws_id.clone(), index: idx });
        }
    }

    /// Jump directly to a specific workspace, tab, and pane (used by the Agent Inbox).
    pub(super) fn jump_to_pane(&mut self, ws_id: &str, tab_idx: usize, pane_id: &str) {
        self.sel = ws_id.to_string();
        self.open_workspace(ws_id);
        self.focus = Focus::Workspace;
        self.zoom = None;
        let mut ops = Vec::new();
        if self.doc.workspace(ws_id).is_some_and(|(_, w)| w.active_tab != tab_idx) {
            ops.push(WsOp::SetActiveTab { workspace: ws_id.to_string(), index: tab_idx });
        }
        ops.push(WsOp::SetFocus { pane: pane_id.to_string() });
        if !ops.is_empty() {
            for op in &ops {
                let _ = workspace::apply(&mut self.doc, op);
            }
            self.actions.push(Action::Update(ops));
        }
    }

    pub(super) fn rename_pane_form(&mut self) {
        let Some(pane) = self.focused_pane() else {
            self.flash_error("open a workspace first");
            return;
        };
        let name = self.doc.pane(&pane).and_then(|(_, _, p)| p.name.clone()).unwrap_or_default();
        self.dialog = Some(Dialog::Form(Form {
            kind: FormKind::RenamePane { pane },
            title: "rename pane (empty: show what it runs)".into(),
            fields: vec![Self::field("name", name)],
            focus: 0,
            error: None,
        }));
    }

    pub(super) fn rename_tab_form(&mut self) {
        let Some((_, t)) = self.active() else {
            self.flash_error("open a workspace first");
            return;
        };
        let (id, name) = (t.id.clone(), t.name.clone());
        self.dialog = Some(Dialog::Form(Form {
            kind: FormKind::RenameTab { id },
            title: "rename tab".into(),
            fields: vec![Self::field("name", name)],
            focus: 0,
            error: None,
        }));
    }

    /// Check an op against a copy of the document, so a refusal is shown at once.
    pub(super) fn check(&self, ops: &[WsOp]) -> Result<(), String> {
        let mut scratch = self.doc.clone();
        ops.iter().try_for_each(|op| workspace::apply(&mut scratch, op))
    }

    pub(super) fn close_pane_confirm(&mut self) {
        if self.need_workspace().is_none() {
            return;
        }
        let Some(pane) = self.focused_pane() else { return };
        if let Err(e) = self.check(&[WsOp::ClosePane { pane: pane.clone() }]) {
            return self.flash_error(&e);
        }
        let what = self.doc.pane(&pane).and_then(|(_, _, p)| p.command.clone()).unwrap_or_else(|| "the shell".into());
        let message = format!("Close this pane? Its program ({what}) will end.");
        self.dialog = Some(Dialog::Confirm { kind: ConfirmKind::ClosePane(pane), message });
    }

    pub(super) fn close_tab_confirm(&mut self) {
        let Some((_, t)) = self.active() else {
            self.flash_error("open a workspace first");
            return;
        };
        let (id, name, n) = (t.id.clone(), t.name.clone(), t.layout.panes().len());
        if let Err(e) = self.check(&[WsOp::CloseTab { id: id.clone() }]) {
            return self.flash_error(&e);
        }
        let message = format!("Close tab \"{name}\" and its {n} pane(s)? Their programs will end.");
        self.dialog = Some(Dialog::Confirm { kind: ConfirmKind::CloseTab(id), message });
    }

    pub(super) fn sidebar_key(&mut self, k: KeyEvent) {
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return;
        }
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => self.move_sel(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_sel(-1),
            KeyCode::Char('g') | KeyCode::Home => self.move_sel(-(self.rows().len() as i32)),
            KeyCode::Char('G') | KeyCode::End => self.move_sel(self.rows().len() as i32),
            KeyCode::Enter => match self.selected() {
                Some(Row::Workspace(id)) => {
                    self.open_workspace(&id);
                    self.focus = Focus::Workspace;
                }
                Some(Row::Project(id)) => self.toggle_collapse(&id),
                None => {}
            },
            KeyCode::Char('z') => {
                if let Some(p) = self.current_project() {
                    self.toggle_collapse(&p);
                }
            }
            KeyCode::Char('a') => self.add_workspace_form(),
            KeyCode::Char('A') => self.add_project_form(),
            KeyCode::Char('i') => self.open_inbox(),
            KeyCode::Char('r') => self.rename_form(),
            KeyCode::Char('e') => self.env_form(),
            KeyCode::Char('D') => self.delete_confirm(),
            KeyCode::Char('J') => self.reorder(Move::Down),
            KeyCode::Char('K') => self.reorder(Move::Up),
            KeyCode::Esc | KeyCode::Tab | KeyCode::Char('l') | KeyCode::Right => self.focus = Focus::Workspace,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.dialog = Some(Dialog::Help(0)),
            _ => {}
        }
    }

    pub(super) fn toggle_collapse(&mut self, project: &str) {
        let Some(p) = self.doc.project(project) else { return };
        let collapsed = !p.collapsed;
        if collapsed && self.doc.workspace(&self.sel).is_some_and(|(q, _)| q.id == project) {
            self.sel = project.to_string();
        }
        self.actions.push(Action::Update(vec![WsOp::SetCollapsed { id: project.to_string(), collapsed }]));
    }

    pub(super) fn reorder(&mut self, dir: Move) {
        let op = match self.selected() {
            Some(Row::Project(id)) => WsOp::MoveProject { id, dir },
            Some(Row::Workspace(id)) => WsOp::MoveWorkspace { id, dir },
            None => return,
        };
        self.actions.push(Action::Update(vec![op]));
    }

}
