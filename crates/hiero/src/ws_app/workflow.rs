//! Per-workspace workflow modal (`ctrl+b f` / sidebar `f`), stage editor forms,
//! and state-machine driving inside `WsApp`.

use super::*;
use crate::workflow::{self, RunStatus, StageSpec, Step, WorkflowDoc, WorkflowRun, WorkflowSpec};

/// State of the per-workspace workflow modal (`ctrl+b f`).
#[derive(Debug, Clone)]
pub struct WorkflowModal {
    pub workspace: String,
    pub cursor: usize,
}

impl WsApp {
    /// Open the workflow modal for the selected sidebar workspace or active workspace.
    pub fn open_workflow(&mut self) {
        let ws_id = match self.focus {
            Focus::Sidebar => match self.selected() {
                Some(Row::Workspace(id)) => Some(id),
                _ => self.open.clone(),
            },
            Focus::Workspace => self.open.clone().or_else(|| match self.selected() {
                Some(Row::Workspace(id)) => Some(id),
                _ => None,
            }),
        };
        let Some(workspace) = ws_id.filter(|id| self.doc.workspace(id).is_some()) else {
            self.flash_error("select or open a workspace first");
            return;
        };
        self.dialog = Some(Dialog::Workflow(WorkflowModal { workspace, cursor: 0 }));
    }

    /// The workflow spec in effect for `ws_id` (custom or built-in default).
    pub fn workspace_workflow(&self, ws_id: &str) -> WorkflowSpec {
        self.doc
            .workspace(ws_id)
            .and_then(|(_, w)| w.workflow.clone())
            .unwrap_or_else(WorkflowSpec::default_spec)
    }

    pub fn workspace_run(&self, ws_id: &str) -> Option<&WorkflowRun> {
        self.workflows.runs.get(ws_id)
    }

    /// Receive a fresh copy of `hiero-workflows` from herdr-core.
    pub fn on_workflows(&mut self, doc: WorkflowDoc) -> Vec<Alert> {
        if doc.version != 0 && doc.version < self.workflows.version {
            return Vec::new();
        }
        self.workflows = doc;
        self.tick_workflows()
    }

    /// An async workflow action finished for `workspace`.
    pub fn on_workflow_done(&mut self, workspace: &str, result: Result<WorkflowDoc, String>) -> Vec<Alert> {
        self.workflow_busy.remove(workspace);
        match result {
            Ok(doc) => self.on_workflows(doc),
            Err(e) => {
                self.flash_error(&format!("workflow: {e}"));
                self.actions.push(Action::LoadWorkflows);
                Vec::new()
            }
        }
    }

    /// Check every active run driven by this Hiero window and queue the next step.
    pub fn tick_workflows(&mut self) -> Vec<Alert> {
        if !self.client_up || !self.synced {
            return Vec::new();
        }
        let mut alerts = Vec::new();
        let keys: Vec<String> = self.workflows.runs.keys().cloned().collect();
        for ws_id in keys {
            if self.workflow_busy.contains(&ws_id) {
                continue;
            }
            let Some(run) = self.workflows.runs.get(&ws_id).cloned() else { continue };
            if run.driver != self.driver_id {
                continue;
            }
            if self.doc.workspace(&ws_id).is_none() {
                continue;
            }
            match workflow::next_step(&run, &self.set) {
                Step::Wait => {}
                Step::Launch { stage, retry, failed_terminal } => {
                    self.workflow_busy.insert(ws_id.clone());
                    self.actions.push(Action::WorkflowAdvance {
                        workspace: ws_id,
                        stage,
                        retry,
                        failed_terminal,
                    });
                }
                Step::PauseForApproval { next_stage } => {
                    self.workflow_busy.insert(ws_id.clone());
                    let cur_name = run.current().map(|s| s.name.as_str()).unwrap_or("stage");
                    let next_name = run.stages.get(next_stage).map(|s| s.name.as_str()).unwrap_or("next");
                    self.actions.push(Action::WorkflowSetStatus {
                        workspace: ws_id.clone(),
                        status: RunStatus::WaitingApproval,
                        note: format!("{cur_name} done — approve to start {next_name}"),
                        next_stage: Some(next_stage),
                    });
                    if let Some(a) = self.workflow_alert(&ws_id, "blocked", &format!("workflow: {cur_name} done, approve {next_name}")) {
                        alerts.push(a);
                    }
                }
                Step::Finish => {
                    self.workflow_busy.insert(ws_id.clone());
                    self.actions.push(Action::WorkflowSetStatus {
                        workspace: ws_id.clone(),
                        status: RunStatus::Done,
                        note: String::new(),
                        next_stage: None,
                    });
                    if let Some(a) = self.workflow_alert(&ws_id, "done", "workflow finished") {
                        alerts.push(a);
                    }
                }
                Step::Fail { reason, terminal: _ } => {
                    self.workflow_busy.insert(ws_id.clone());
                    self.actions.push(Action::WorkflowSetStatus {
                        workspace: ws_id.clone(),
                        status: RunStatus::Failed,
                        note: reason.clone(),
                        next_stage: None,
                    });
                    if let Some(a) = self.workflow_alert(&ws_id, "blocked", &format!("workflow failed: {reason}")) {
                        alerts.push(a);
                    }
                }
            }
        }
        alerts
    }

    fn workflow_alert(&self, ws_id: &str, what: &str, detail: &str) -> Option<Alert> {
        if self.mute_active && self.open.as_deref() == Some(ws_id) {
            return None;
        }
        let (p, w) = self.doc.workspace(ws_id)?;
        Some(Alert {
            what: what.into(),
            title: format!("{} › {}", p.name, w.name),
            body: format!("{} › {} — {detail}", p.name, w.name),
        })
    }

    /// Handle keys inside `Dialog::Workflow`.
    pub(super) fn workflow_key(&mut self, k: KeyEvent) {
        let Some(Dialog::Workflow(modal)) = self.dialog.as_ref() else { return };
        let modal = modal.clone();
        let ws_id = modal.workspace.clone();
        let spec = self.workspace_workflow(&ws_id);
        let len = spec.stages.len();
        let cursor = modal.cursor.min(len.saturating_sub(1));

        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => self.dialog = None,
            KeyCode::Char('j') | KeyCode::Down if len > 0 => {
                if let Some(Dialog::Workflow(m)) = self.dialog.as_mut() {
                    m.cursor = (cursor + 1).min(len - 1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up if len > 0 => {
                if let Some(Dialog::Workflow(m)) = self.dialog.as_mut() {
                    m.cursor = cursor.saturating_sub(1);
                }
            }
            KeyCode::Char('e') if len > 0 => {
                self.open_stage_form(ws_id, Some(cursor), &spec.stages[cursor]);
            }
            KeyCode::Char('a') => {
                let blank = StageSpec {
                    name: String::new(),
                    command: String::new(),
                    prompt: String::new(),
                    approve: false,
                    on_fail: None,
                    max_retries: 0,
                };
                self.open_stage_form(ws_id, None, &blank);
            }
            KeyCode::Char('d') if len > 0 => {
                if len <= 1 {
                    self.flash_error("workflow needs at least one stage");
                    return;
                }
                let mut next = spec;
                let removed = next.stages.remove(cursor);
                // Drop dangling on_fail references to the deleted stage so validation still passes.
                for s in &mut next.stages {
                    if s.on_fail.as_deref() == Some(removed.name.as_str()) {
                        s.on_fail = None;
                        s.max_retries = 0;
                    }
                }
                if let Some(Dialog::Workflow(m)) = self.dialog.as_mut() {
                    m.cursor = cursor.min(next.stages.len().saturating_sub(1));
                }
                self.save_workflow(&ws_id, Some(next));
            }
            KeyCode::Char('J') if cursor + 1 < len => {
                let mut next = spec;
                next.stages.swap(cursor, cursor + 1);
                if let Some(Dialog::Workflow(m)) = self.dialog.as_mut() {
                    m.cursor = cursor + 1;
                }
                self.save_workflow(&ws_id, Some(next));
            }
            KeyCode::Char('K') if cursor > 0 => {
                let mut next = spec;
                next.stages.swap(cursor, cursor - 1);
                if let Some(Dialog::Workflow(m)) = self.dialog.as_mut() {
                    m.cursor = cursor - 1;
                }
                self.save_workflow(&ws_id, Some(next));
            }
            KeyCode::Char('R') => {
                if let Some(Dialog::Workflow(m)) = self.dialog.as_mut() {
                    m.cursor = 0;
                }
                self.save_workflow(&ws_id, None);
                self.flash_info("workflow reset to default");
            }
            KeyCode::Char('r') => {
                if self.workspace_run(&ws_id).is_some_and(|r| r.status.is_active()) {
                    self.flash_error("workflow is already active — press S to stop it first");
                    return;
                }
                let ws_name = self.doc.workspace(&ws_id).map(|(_, w)| w.name.clone()).unwrap_or_default();
                self.dialog = Some(Dialog::Form(Form {
                    kind: FormKind::WorkflowTask { workspace: ws_id },
                    title: format!("run workflow in {ws_name}"),
                    fields: vec![Self::field_hint("task", "what should the agents build / verify?", "")],
                    focus: 0,
                    error: None,
                }));
            }
            KeyCode::Char('y') => {
                let Some(run) = self.workspace_run(&ws_id).cloned() else {
                    self.flash_error("no active workflow");
                    return;
                };
                if run.status != RunStatus::WaitingApproval {
                    self.flash_error("workflow is not waiting for approval");
                    return;
                }
                if self.workflow_busy.contains(&ws_id) {
                    return;
                }
                self.workflow_busy.insert(ws_id.clone());
                self.actions.push(Action::WorkflowAdvance {
                    workspace: ws_id,
                    stage: run.stage,
                    retry: false,
                    failed_terminal: None,
                });
            }
            KeyCode::Char('n') => {
                let Some(run) = self.workspace_run(&ws_id).cloned() else {
                    self.flash_error("no active workflow");
                    return;
                };
                if !run.status.is_active() || self.workflow_busy.contains(&ws_id) {
                    return;
                }
                self.workflow_busy.insert(ws_id.clone());
                if run.status == RunStatus::WaitingApproval {
                    self.actions.push(Action::WorkflowAdvance {
                        workspace: ws_id,
                        stage: run.stage,
                        retry: false,
                        failed_terminal: None,
                    });
                } else if run.stage + 1 >= run.stages.len() {
                    self.actions.push(Action::WorkflowSetStatus {
                        workspace: ws_id,
                        status: RunStatus::Done,
                        note: String::new(),
                        next_stage: None,
                    });
                } else {
                    self.actions.push(Action::WorkflowAdvance {
                        workspace: ws_id,
                        stage: run.stage + 1,
                        retry: false,
                        failed_terminal: None,
                    });
                }
            }
            KeyCode::Char('S') => {
                let Some(run) = self.workspace_run(&ws_id).cloned() else {
                    self.flash_error("no active workflow");
                    return;
                };
                if !run.status.is_active() {
                    self.flash_error("workflow is not running");
                    return;
                }
                self.workflow_busy.insert(ws_id.clone());
                self.actions.push(Action::WorkflowStop {
                    workspace: ws_id,
                    terminal: run.terminal,
                });
            }
            KeyCode::Enter => {
                if let Some(run) = self.workspace_run(&ws_id).cloned()
                    && let Some((_, w)) = self.doc.workspace(&ws_id)
                    && let Some(tab_idx) = w.tabs.iter().position(|t| t.id == run.tab)
                {
                    let pane_id = run
                        .pane
                        .filter(|pid| w.tabs[tab_idx].layout.find(pid).is_some())
                        .unwrap_or_else(|| w.tabs[tab_idx].focus.clone());
                    self.dialog = None;
                    self.jump_to_pane(&ws_id, tab_idx, &pane_id);
                }
            }
            _ => {}
        }
    }

    fn save_workflow(&mut self, ws_id: &str, spec: Option<WorkflowSpec>) {
        let op = WsOp::SetWorkflow { id: ws_id.to_string(), workflow: spec };
        if let Err(e) = self.check(std::slice::from_ref(&op)) {
            self.flash_error(&e);
            return;
        }
        self.actions.push(Action::Update(vec![op]));
    }

    fn open_stage_form(&mut self, workspace: String, index: Option<usize>, stage: &StageSpec) {
        let title = match index {
            Some(i) => format!("edit stage {}: {}", i + 1, stage.name),
            None => "add workflow stage".into(),
        };
        let fields = vec![
            Self::field_hint("name", "e.g. plan, code, verify", &stage.name),
            Self::field_hint("command", "empty = reuse open agent pane; else e.g. claude … / cargo test", &stage.command),
            Field {
                label: "prompt",
                placeholder: "empty = shell command; supports {task} {run_dir} {prompt_file} {last_error}",
                is_dir: false,
                toggle: None,
                input: TextInput::multiline(&stage.prompt),
            },
            Self::field_toggle("approve", "pause for OK before next stage", stage.approve),
            Self::field_hint("on_fail", "optional stage name to retry on failure", stage.on_fail.as_deref().unwrap_or("")),
            Self::field_hint("retries", "max on_fail retries (0-9)", stage.max_retries.to_string()),
        ];
        self.dialog = Some(Dialog::Form(Form {
            kind: FormKind::WorkflowStage { workspace, index },
            title,
            fields,
            focus: 0,
            error: None,
        }));
    }

    /// Submit a `FormKind::WorkflowStage` or `FormKind::WorkflowTask` form.
    /// Returns `None` if handled, or `Some(form)` if it belongs to another form kind.
    pub(super) fn submit_workflow_form(&mut self, form: Form) -> Option<Form> {
        match &form.kind {
            FormKind::WorkflowStage { workspace, index } => {
                let workspace = workspace.clone();
                let index = *index;
                let name = form.fields[0].input.value().trim().to_string();
                let command = form.fields[1].input.value().trim().to_string();
                let prompt = form.fields[2].input.value().to_string();
                let approve = form.fields[3].toggle.unwrap_or(false);
                let on_fail_raw = form.fields[4].input.value().trim().to_string();
                let on_fail = (!on_fail_raw.is_empty()).then_some(on_fail_raw);
                let retries_raw = form.fields[5].input.value().trim();
                let max_retries: u8 = if retries_raw.is_empty() {
                    0
                } else {
                    match retries_raw.parse::<u8>() {
                        Ok(n) if n <= 9 => n,
                        _ => {
                            self.form_error(form, "retries must be a number from 0 to 9".into());
                            return None;
                        }
                    }
                };
                let stage = StageSpec { name, command, prompt, approve, on_fail, max_retries };
                let mut spec = self.workspace_workflow(&workspace);
                let new_cursor = match index {
                    Some(i) if i < spec.stages.len() => {
                        let old_name = spec.stages[i].name.clone();
                        spec.stages[i] = stage.clone();
                        if old_name != stage.name {
                            for s in &mut spec.stages {
                                if s.on_fail.as_deref() == Some(old_name.as_str()) {
                                    s.on_fail = Some(stage.name.clone());
                                }
                            }
                        }
                        i
                    }
                    _ => {
                        spec.stages.push(stage);
                        spec.stages.len() - 1
                    }
                };
                if let Err(e) = spec.validate() {
                    self.form_error(form, e);
                    return None;
                }
                let op = WsOp::SetWorkflow { id: workspace.clone(), workflow: Some(spec) };
                if let Err(e) = self.check(std::slice::from_ref(&op)) {
                    self.form_error(form, e);
                    return None;
                }
                self.actions.push(Action::Update(vec![op]));
                self.dialog = Some(Dialog::Workflow(WorkflowModal { workspace, cursor: new_cursor }));
                None
            }
            FormKind::WorkflowTask { workspace } => {
                let workspace = workspace.clone();
                let task = form.fields[0].input.value().trim().to_string();
                if task.is_empty() {
                    self.form_error(form, "enter a task description".into());
                    return None;
                }
                let spec = self.workspace_workflow(&workspace);
                if let Err(e) = spec.validate() {
                    self.form_error(form, e);
                    return None;
                }
                let reuse_pane = self.doc.workspace(&workspace).and_then(|(_, w)| {
                    let tab = w.tabs.get(w.active_tab)?;
                    let pane_id = tab.focus.clone();
                    let addr = self.pane_terminal(&pane_id)?.address.clone();
                    Some((tab.id.clone(), pane_id, addr))
                });
                self.workflow_busy.insert(workspace.clone());
                self.actions.push(Action::WorkflowStart {
                    workspace: workspace.clone(),
                    task,
                    spec,
                    reuse_pane,
                });
                self.open_workspace(&workspace);
                self.focus = Focus::Workspace;
                None
            }
            _ => Some(form),
        }
    }
}
