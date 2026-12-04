//! Form and confirmation dialogs.

use super::*;

impl WsApp {
    // ---- dialogs ----------------------------------------------------------------

    pub(super) fn field(label: &'static str, text: impl Into<String>) -> Field {
        Field { label, placeholder: "", is_dir: false, input: TextInput::new(text) }
    }

    pub(super) fn field_hint(label: &'static str, placeholder: &'static str, text: impl Into<String>) -> Field {
        Field { label, placeholder, is_dir: false, input: TextInput::new(text) }
    }

    pub(super) fn field_dir(label: &'static str, placeholder: &'static str, text: impl Into<String>) -> Field {
        Field { label, placeholder, is_dir: true, input: TextInput::new(text) }
    }

    pub fn add_project_form(&mut self) {
        self.dialog = Some(Dialog::Form(Form {
            kind: FormKind::AddProject,
            title: "new project".into(),
            fields: vec![
                Self::field_hint("name", "e.g. myapp", ""),
                Self::field_dir("folder", "~/code/myapp", self.launch_dir.clone()),
            ],
            focus: 0,
            error: None,
        }));
    }

    pub fn add_workspace_form(&mut self) {
        let Some(pid) = self.current_project() else {
            self.flash_error("add a project first");
            return;
        };
        let (name, root) = self.doc.project(&pid).map(|p| (p.name.clone(), p.root.clone())).unwrap_or_default();
        self.dialog = Some(Dialog::Form(Form {
            kind: FormKind::AddWorkspace { project: pid },
            title: format!("new workspace in {name}"),
            fields: vec![
                Self::field_hint("name", "e.g. frontend", ""),
                Self::field_dir("folder", "workspace folder", root),
            ],
            focus: 0,
            error: None,
        }));
    }

    pub(super) fn theme_picker(&mut self) {
        let cur = self.active_theme.as_deref().unwrap_or("default");
        let index = crate::theme::PRESETS.iter().position(|&p| p == cur).unwrap_or(0);
        let previous = self.active_theme.clone();
        self.dialog = Some(Dialog::Theme { index, previous });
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

    pub(super) fn rename_form(&mut self) {
        let (id, what, name) = match self.selected() {
            Some(Row::Project(id)) => {
                let name = self.doc.project(&id).map(|p| p.name.clone()).unwrap_or_default();
                (id, "project", name)
            }
            Some(Row::Workspace(id)) => {
                let name = self.doc.workspace(&id).map(|(_, w)| w.name.clone()).unwrap_or_default();
                (id, "workspace", name)
            }
            None => return,
        };
        self.dialog = Some(Dialog::Form(Form {
            kind: FormKind::Rename { id },
            title: format!("rename {what}"),
            fields: vec![Self::field("name", name)],
            focus: 0,
            error: None,
        }));
    }

    /// Edit the environment of the cursor's project.
    pub(super) fn env_form(&mut self) {
        let Some(p) = self.current_project().and_then(|id| self.doc.project(&id)) else {
            self.flash_error("add a project first");
            return;
        };
        self.dialog = Some(Dialog::Form(Form {
            kind: FormKind::Env { project: p.id.clone() },
            title: format!("env of {} (every new terminal gets it)", p.name),
            fields: vec![Field {
                label: "env",
                placeholder: "KEY=VALUE (one per line)",
                is_dir: false,
                input: TextInput::multiline(workspace::env_text(&p.env)),
            }],
            focus: 0,
            error: None,
        }));
    }

    /// The terminals of every pane of a workspace or project.
    pub(super) fn terminals_of(&self, id: &str) -> Vec<String> {
        let ws: Vec<&Workspace> = match self.doc.project(id) {
            Some(p) => p.workspaces.iter().collect(),
            None => self.doc.workspace(id).map(|(_, w)| w).into_iter().collect(),
        };
        let mut v: Vec<String> = ws.iter().flat_map(|w| w.all_panes()).filter_map(|p| p.terminal.clone()).collect();
        let ids: Vec<String> = ws.iter().map(|w| w.id.clone()).collect();
        v.extend(self.labelled(LABEL_WS, &ids));
        v.sort();
        v.dedup();
        v
    }

    pub(super) fn delete_confirm(&mut self) {
        let what = match self.selected() {
            Some(Row::Project(id)) => {
                let Some(p) = self.doc.project(&id) else { return };
                format!("project \"{}\" and its {} workspace(s)", p.name, p.workspaces.len())
            }
            Some(Row::Workspace(id)) => {
                let Some((_, w)) = self.doc.workspace(&id) else { return };
                format!("workspace \"{}\"", w.name)
            }
            None => return,
        };
        let message = format!("Delete {what}?\nEnd its terminals, or keep them running.");
        self.dialog = Some(Dialog::Confirm { kind: ConfirmKind::Delete(self.sel.clone()), message });
    }

    pub(super) fn dialog_key(&mut self, k: KeyEvent) {
        match self.dialog.as_mut() {
            Some(Dialog::Help(top)) => {
                // The help may be taller than the screen: it scrolls, any other key closes.
                let max = ws_ui::help_lines("").len().saturating_sub(self.screen.height.saturating_sub(4) as usize);
                match k.code {
                    KeyCode::Char('j') | KeyCode::Down => *top = (*top + 1).min(max),
                    KeyCode::Char('k') | KeyCode::Up => *top = top.saturating_sub(1),
                    KeyCode::PageDown | KeyCode::Char(' ') => *top = (*top + 10).min(max),
                    KeyCode::PageUp => *top = top.saturating_sub(10),
                    KeyCode::Char('g') | KeyCode::Home => *top = 0,
                    KeyCode::Char('G') | KeyCode::End => *top = max,
                    _ => self.dialog = None,
                }
            }
            Some(Dialog::Confirm { kind, .. }) => match k.code {
                KeyCode::Char('y' | 'Y') => {
                    let kind = kind.clone();
                    self.dialog = None;
                    self.confirmed(kind);
                }
                // Only a delete has a third answer: keep the terminals.
                KeyCode::Char('k' | 'K') if matches!(kind, ConfirmKind::Delete(_)) => {
                    let ConfirmKind::Delete(id) = kind.clone() else { return };
                    self.dialog = None;
                    self.delete(id, false);
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => self.dialog = None,
                _ => {}
            },
            Some(Dialog::Form(f)) => match k.code {
                KeyCode::Esc => self.dialog = None,
                // The way to save a form whose Enter adds a line.
                KeyCode::Char('s') if k.modifiers.contains(KeyModifiers::CONTROL) => self.submit_form(),
                KeyCode::Char('n') if k.modifiers.contains(KeyModifiers::CONTROL) && f.fields[f.focus].is_dir => {
                    if let Some(done) = complete_dir(f.fields[f.focus].input.value()) {
                        f.fields[f.focus].input = TextInput::new(done);
                        f.error = None;
                    }
                }
                _ if f.fields[f.focus].input.multiline && !matches!(k.code, KeyCode::Tab | KeyCode::BackTab) => {
                    if f.fields[f.focus].input.handle(k) {
                        f.error = None;
                    }
                }
                KeyCode::Tab | KeyCode::Down => f.focus = (f.focus + 1) % f.fields.len(),
                KeyCode::BackTab | KeyCode::Up => f.focus = (f.focus + f.fields.len() - 1) % f.fields.len(),
                KeyCode::Enter if f.focus + 1 < f.fields.len() => f.focus += 1,
                KeyCode::Enter => self.submit_form(),
                _ => {
                    if f.fields[f.focus].input.handle(k) {
                        f.error = None;
                    }
                }
            },
            Some(Dialog::Theme { index, previous }) => {
                let presets = crate::theme::PRESETS;
                match k.code {
                    KeyCode::Char('j') | KeyCode::Down | KeyCode::Char('k') | KeyCode::Up => {
                        let step = if matches!(k.code, KeyCode::Char('j') | KeyCode::Down) { 1 } else { presets.len() - 1 };
                        *index = (*index + step) % presets.len();
                        let name = presets[*index].to_string();
                        self.active_theme = Some(name.clone());
                        self.actions.push(Action::SetTheme(Some(name)));
                    }
                    KeyCode::Enter => {
                        let name = presets[*index].to_string();
                        self.active_theme = Some(name.clone());
                        self.actions.push(Action::SetTheme(Some(name.clone())));
                        self.dialog = None;
                        self.flash_info(&format!("theme: {name} (set [theme] preset = \"{name}\" in config.toml to keep)"));
                    }
                    KeyCode::Esc | KeyCode::Char('q') => {
                        let prev = previous.clone();
                        self.active_theme = prev.clone();
                        self.actions.push(Action::SetTheme(prev));
                        self.dialog = None;
                    }
                    _ => {}
                }
            }
            Some(Dialog::Inbox(_)) => self.inbox_key(k),
            None => {}
        }
    }

    /// Every recorded or labelled terminal belonging to `panes`.
    fn pane_terminals(&self, panes: &[String]) -> Vec<String> {
        let mut terminals: Vec<String> = panes.iter().filter_map(|id| self.terminal_of(id)).collect();
        terminals.extend(self.labelled(LABEL_PANE, panes));
        terminals.sort();
        terminals.dedup();
        terminals
    }

    /// The answer was yes.
    pub(super) fn confirmed(&mut self, kind: ConfirmKind) {
        match kind {
            ConfirmKind::Delete(id) => self.delete(id, true),
            ConfirmKind::ClosePane(pane) => {
                let terminals = self.pane_terminals(std::slice::from_ref(&pane));
                self.close_with(terminals, WsOp::ClosePane { pane });
            }
            ConfirmKind::CloseTab(id) => {
                let ids: Vec<String> = self
                    .doc
                    .tab(&id)
                    .map(|(_, t)| t.all_panes().iter().map(|p| p.id.clone()).collect())
                    .unwrap_or_default();
                let terminals = self.pane_terminals(&ids);
                self.close_with(terminals, WsOp::CloseTab { id });
            }
            ConfirmKind::RestartEnv(panes) => self.restart_panes(&panes),
        }
    }

    /// The document now holds the environment we sent: offer to restart the
    /// project's running terminals so they pick it up.
    pub(super) fn offer_restart(&mut self) {
        if self.dialog.is_some() {
            return;
        }
        let Some((project, _)) = self.pending_env.take_if(|(id, env)| self.doc.project(id).is_some_and(|p| p.env == *env)) else {
            return;
        };
        let Some(p) = self.doc.project(&project) else { return };
        let panes = running_panes(&self.doc, &self.set, &project, self.self_addr.as_deref());
        if panes.is_empty() {
            return;
        }
        let list: Vec<String> = panes.iter().map(|(_, what)| format!("  {what}")).collect();
        let message = format!(
            "Restart {} terminal{} in {} to apply the new env?\n{}",
            panes.len(),
            if panes.len() == 1 { "" } else { "s" },
            p.name,
            list.join("\n")
        );
        let ids = panes.into_iter().map(|(id, _)| id).collect();
        self.dialog = Some(Dialog::Confirm { kind: ConfirmKind::RestartEnv(ids), message });
    }

    /// End these panes' programs and start a fresh one in each. Panes that are
    /// not on screen get theirs in the background.
    pub(super) fn restart_panes(&mut self, panes: &[String]) {
        for pane in panes {
            if self.starting.contains(pane) {
                continue;
            }
            let Some((w, _, _)) = self.doc.any_pane(pane) else { continue };
            let ws = w.id.clone();
            let old = self.pane_terminals(std::slice::from_ref(pane));
            let on_screen = self.open.as_deref() == Some(ws.as_str()) && self.on_screen(pane);
            self.slots.remove(pane);
            self.actions.push(Action::Detach(pane.clone()));
            if on_screen {
                self.open_slot(pane, true, true);
            } else if let Some(Plan::Start { pane, params }) = plan(&self.doc, &self.set, &ws, pane, true) {
                self.starting.insert(pane.clone());
                self.actions.push(Action::Start { pane, params });
            }
            if !old.is_empty() {
                self.actions.push(Action::Kill(old));
            }
        }
    }

    /// Delete a project or workspace; with `kill` its terminals end after the delete succeeds.
    pub(super) fn delete(&mut self, id: String, kill: bool) {
        let terminals = if kill { self.terminals_of(&id) } else { vec![] };
        let op = if self.doc.project(&id).is_some() { WsOp::DeleteProject { id } } else { WsOp::DeleteWorkspace { id } };
        if terminals.is_empty() {
            self.actions.push(Action::Update(vec![op]));
        } else {
            self.actions.push(Action::UpdateThenKill { ops: vec![op], kill: terminals });
        }
    }

    /// Drop the pane or tab from the document, then end its programs.
    pub(super) fn close_with(&mut self, terminals: Vec<String>, op: WsOp) {
        if let Err(e) = self.check(std::slice::from_ref(&op)) {
            return self.flash_error(&e);
        }
        self.zoom = None;
        if terminals.is_empty() {
            self.actions.push(Action::Update(vec![op]));
        } else {
            self.actions.push(Action::UpdateThenKill { ops: vec![op], kill: terminals });
        }
    }

    /// Check the form against the document first, so mistakes show up inside
    /// the dialog instead of after it closed.
    pub(super) fn submit_form(&mut self) {
        let Some(Dialog::Form(form)) = self.dialog.take() else { return };
        let built = self.build_op(&form);
        match built {
            Ok((ops, pending_sel, pending_open)) => {
                if let Err(e) = self.check(&ops) {
                    return self.form_error(form, e);
                }
                if let (FormKind::Env { project }, [WsOp::SetProjectEnv { env, .. }]) = (&form.kind, &ops[..])
                    && self.doc.project(project).is_some_and(|p| p.env != *env)
                {
                    self.pending_env = Some((project.clone(), env.clone()));
                }
                self.pending_sel = pending_sel;
                self.pending_open = pending_open;
                self.zoom = None;
                self.actions.push(Action::Update(ops));
            }
            Err(e) => self.form_error(form, e),
        }
    }

    pub(super) fn form_error(&mut self, mut form: Form, e: String) {
        form.error = Some(e);
        self.dialog = Some(Dialog::Form(form));
    }

    /// The op, and the project / workspace to select or open once it lands.
    #[allow(clippy::type_complexity)]
    pub(super) fn build_op(&self, form: &Form) -> Result<(Vec<WsOp>, Option<String>, Option<String>), String> {
        if let FormKind::Env { project } = &form.kind {
            let env = workspace::parse_env(form.fields[0].input.value())?;
            return Ok((vec![WsOp::SetProjectEnv { id: project.clone(), env }], None, None));
        }
        let name = form.fields[0].input.value().trim().to_string();
        let folder = || existing_dir(form.fields[1].input.value());
        Ok(match &form.kind {
            FormKind::AddProject => {
                let id = new_id("p");
                (vec![WsOp::AddProject { id: id.clone(), name, root: folder()? }], Some(id), None)
            }
            FormKind::AddWorkspace { project } => {
                let id = new_id("w");
                let op = WsOp::AddWorkspace {
                    project: project.clone(),
                    id: id.clone(),
                    name,
                    folder: folder()?,
                    tab_id: new_id("t"),
                    pane_id: new_id("n"),
                };
                (vec![op], None, Some(id))
            }
            FormKind::Rename { id } => {
                let op = if self.doc.project(id).is_some() {
                    WsOp::RenameProject { id: id.clone(), name }
                } else {
                    WsOp::RenameWorkspace { id: id.clone(), name }
                };
                (vec![op], None, None)
            }
            FormKind::RenameTab { id } => (vec![WsOp::RenameTab { id: id.clone(), name }], None, None),
            FormKind::RenamePane { pane } => {
                let name = (!name.is_empty()).then_some(name);
                (vec![WsOp::RenamePane { pane: pane.clone(), name }], None, None)
            }
            FormKind::NewTab { workspace } => {
                let cmd = (!name.is_empty()).then_some(name);
                let ops = self.new_tab_ops(workspace, cmd);
                (ops.ok_or("the workspace is gone")?, None, None)
            }
            FormKind::NewSplit { pane, dir } => {
                let cmd = (!name.is_empty()).then_some(name);
                (self.split_ops(pane, *dir, cmd), None, None)
            }
            FormKind::Env { .. } => unreachable!("handled above"),
        })
    }
}

/// An existing folder as an absolute path (`~` and relative paths allowed).
fn existing_dir(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("the folder can't be empty".into());
    }
    let abs = paths::canonical(&expand_home(text)).map_err(|_| format!("{text}: no such folder"))?;
    if !std::path::Path::new(&abs).is_dir() {
        return Err(format!("{text} is not a folder"));
    }
    Ok(abs)
}

/// Fast non-canonical check for live `✓` / `✗` feedback in folder inputs.
pub fn is_existing_dir(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && std::path::Path::new(&expand_home(text)).is_dir()
}

/// Complete a partial directory path to its longest common matching subdirectory
/// (or the first matching subdirectory when already at the common prefix).
pub fn complete_dir(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let expanded = expand_home(if trimmed.is_empty() { "." } else { trimmed });
    let expanded_str = expanded.to_string_lossy();
    let path = expanded.as_path();
    let ends_sep = expanded_str.ends_with('/') || expanded_str.ends_with(std::path::MAIN_SEPARATOR);
    let (dir, prefix) = if ends_sep && path.is_dir() {
        (path, "")
    } else {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| std::path::Path::new("."));
        let stem = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        (parent, stem)
    };
    let mut matches: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with(prefix) && (!name.starts_with('.') || prefix.starts_with('.')))
        .collect();
    if matches.is_empty() {
        return None;
    }
    matches.sort();
    let common = matches.iter().skip(1).fold(matches[0].as_str(), |acc, s| {
        let len = acc.bytes().zip(s.bytes()).take_while(|(a, b)| a == b).count();
        let mut cut = len;
        while !acc.is_char_boundary(cut) {
            cut -= 1;
        }
        &acc[..cut]
    });
    let chosen = if common.len() > prefix.len() { common } else { matches[0].as_str() };
    let mut full = dir.join(chosen).to_string_lossy().into_owned();
    if matches.len() == 1 || common.len() <= prefix.len() {
        full.push(std::path::MAIN_SEPARATOR);
    }
    Some(full)
}
