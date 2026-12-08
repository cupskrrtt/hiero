//! Per-workspace agent workflows (`plan -> code -> verify`, or custom stages).
//!
//! Workflow definitions live on each [`crate::workspace::Workspace`] in `hiero-ws`.
//! Active run state lives in its own herdr-core document (`hiero-workflows`) so
//! stage transitions never churn layouts and survive restarting Hiero.

use hc_client::{AgentState, Client, ErrorKind, TerminalSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub const DOC_NAME: &str = "hiero-workflows";

fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// One stage in a workspace workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageSpec {
    pub name: String,
    /// Command line run in the stage's pane (agent CLI or shell command).
    pub command: String,
    /// Empty => shell command (passes iff exit code 0).
    /// Non-empty => agent stage (rendered to `{prompt_file}`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// Pause for user approval after this stage succeeds before starting the next.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approve: bool,
    /// Optional stage name to jump back to when this stage fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_fail: Option<String>,
    /// Maximum retries via `on_fail`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub max_retries: u8,
}

impl StageSpec {
    pub fn is_agent(&self) -> bool {
        !self.prompt.trim().is_empty()
    }
}

/// Ordered stages saved on a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowSpec {
    pub stages: Vec<StageSpec>,
}

impl Default for WorkflowSpec {
    fn default() -> Self {
        Self::default_spec()
    }
}

impl WorkflowSpec {
    /// Built-in starter workflow (`plan -> code -> verify`) shown until customized.
    pub fn default_spec() -> Self {
        Self {
            stages: vec![
                StageSpec {
                    name: "plan".into(),
                    command: r#"claude "Read {prompt_file} and follow it.""#.into(),
                    prompt: "Plan this task: {task}\n\nWrite a concise implementation plan to {run_dir}/plan.md. Do not edit source code.".into(),
                    approve: true,
                    on_fail: None,
                    max_retries: 0,
                },
                StageSpec {
                    name: "code".into(),
                    command: String::new(),
                    prompt: "Implement the plan in {run_dir}/plan.md for: {task}\n\nPrevious verification error (if any):\n{last_error}".into(),
                    approve: false,
                    on_fail: None,
                    max_retries: 0,
                },
                StageSpec {
                    name: "verify".into(),
                    command: "cargo test".into(),
                    prompt: String::new(),
                    approve: false,
                    on_fail: Some("code".into()),
                    max_retries: 2,
                },
            ],
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.stages.is_empty() {
            return Err("workflow needs at least one stage".into());
        }
        let mut names = std::collections::HashSet::new();
        for s in &self.stages {
            let name = s.name.trim();
            if name.is_empty() {
                return Err("stage name can't be empty".into());
            }
            if !names.insert(name.to_string()) {
                return Err(format!("duplicate stage name \"{name}\""));
            }
            if s.command.trim().is_empty() && !s.is_agent() {
                return Err(format!("stage \"{name}\" needs a command or a prompt"));
            }
        }
        for s in &self.stages {
            if let Some(target) = s.on_fail.as_deref().map(str::trim).filter(|t| !t.is_empty())
                && !names.contains(target)
            {
                return Err(format!("stage \"{}\" on_fail \"{target}\" doesn't match any stage", s.name));
            }
        }
        Ok(())
    }
}

/// Lifecycle of a workflow run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    WaitingApproval,
    Done,
    Failed,
    Stopped,
}

impl RunStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::WaitingApproval)
    }
}

/// One workflow run belonging to a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub id: String,
    pub workspace: String,
    pub tab: String,
    pub task: String,
    pub run_dir: String,
    pub stages: Vec<StageSpec>,
    pub stage: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// Reusable interactive agent pane/terminal/command kept across agent stages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_terminal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_command: Option<String>,
    /// Reusable shell-stage pane so retries don't keep splitting new panes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_pane: Option<String>,
    #[serde(default)]
    pub start_turn: u64,
    #[serde(default)]
    pub retries: u8,
    #[serde(default)]
    pub attempt: u8,
    #[serde(default)]
    pub last_error: String,
    pub status: RunStatus,
    /// Identifies the Hiero window driving this run so two windows don't double-start a stage.
    pub driver: String,
    #[serde(default)]
    pub note: String,
}

impl WorkflowRun {
    pub fn current(&self) -> Option<&StageSpec> {
        self.stages.get(self.stage)
    }

    pub fn summary(&self) -> String {
        let total = self.stages.len().max(1);
        let stage_name = self.current().map(|s| s.name.as_str()).unwrap_or("?");
        match self.status {
            RunStatus::Running => format!("stage {}/{total} {stage_name} · running", self.stage + 1),
            RunStatus::WaitingApproval => format!("stage {}/{total} {stage_name} · approve to continue", self.stage + 1),
            RunStatus::Done => format!("done ({total}/{total} stages)"),
            RunStatus::Failed => {
                if self.note.is_empty() {
                    format!("failed at {stage_name}")
                } else {
                    format!("failed: {}", self.note)
                }
            }
            RunStatus::Stopped => format!("stopped at {stage_name}"),
        }
    }
}

/// All workflow runs stored in `herdr-core` doc `hiero-workflows`, keyed by workspace id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowDoc {
    #[serde(default)]
    pub runs: BTreeMap<String, WorkflowRun>,
    #[serde(skip)]
    pub version: u64,
}

impl WorkflowDoc {
    pub fn from_value(v: &Value) -> Result<Self, String> {
        if v.is_null() {
            return Ok(Self::default());
        }
        Self::deserialize(v).map_err(|e| format!("doc {DOC_NAME} unreadable: {e}"))
    }
}

/// Read `hiero-workflows` from herdr-core.
pub async fn load(c: &Client) -> Result<WorkflowDoc, String> {
    let got = c.doc_get(DOC_NAME).await.map_err(|e| e.to_string())?;
    let mut doc = WorkflowDoc::from_value(&got.value)?;
    doc.version = got.version;
    Ok(doc)
}

/// Read-modify-write `hiero-workflows`, retrying on concurrent version conflicts.
pub async fn update(c: &Client, mutate: impl Fn(&mut WorkflowDoc)) -> Result<WorkflowDoc, String> {
    for _ in 0..6 {
        let mut doc = load(c).await?;
        mutate(&mut doc);
        let val = serde_json::to_value(&doc).map_err(|e| e.to_string())?;
        match c.doc_set(DOC_NAME, &val, doc.version).await {
            Ok(set) => {
                doc.version = set.version;
                return Ok(doc);
            }
            Err(e) if e.is_kind(ErrorKind::Conflict) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("another window kept changing workflow state; try again".into())
}

/// What the workflow driver should do next for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Wait,
    Launch { stage: usize, retry: bool, failed_terminal: Option<String> },
    PauseForApproval { next_stage: usize },
    Finish,
    Fail { reason: String, terminal: Option<String> },
}

/// Pure transition function: decides the next step for `run` given live terminals.
pub fn next_step(run: &WorkflowRun, set: &TerminalSet) -> Step {
    if run.status != RunStatus::Running {
        return Step::Wait;
    }
    let Some(cur) = run.current() else {
        return Step::Finish;
    };
    if run.pane.is_none() {
        return Step::Launch { stage: run.stage, retry: false, failed_terminal: None };
    }
    let Some(addr) = run.terminal.as_deref() else {
        return Step::Wait;
    };
    let Some(t) = set.get(addr) else {
        // Wait until the newly spawned terminal appears in the snapshot/event stream.
        return Step::Wait;
    };

    enum Outcome {
        Busy,
        Passed,
        Failed(String),
    }

    let outcome = if !t.is_live() {
        if t.reason.as_deref() == Some("killed") {
            Outcome::Failed(format!("{}: killed", cur.name))
        } else if t.exit_code == Some(0) || (cur.is_agent() && t.exit_code.is_none()) {
            Outcome::Passed
        } else {
            let code = t.exit_code.map(|c| format!("exit code {c}")).unwrap_or_else(|| "exited".into());
            Outcome::Failed(format!("{}: {code}", cur.name))
        }
    } else if !cur.is_agent() {
        Outcome::Busy
    } else {
        match t.agent_state() {
            AgentState::Error => {
                let msg = t.status.as_ref().map(|s| s.msg.trim()).filter(|m| !m.is_empty());
                let reason = match msg {
                    Some(m) => format!("{}: {m}", cur.name),
                    None => format!("{}: agent error", cur.name),
                };
                Outcome::Failed(reason)
            }
            AgentState::Done | AgentState::Idle if t.turn > run.start_turn => Outcome::Passed,
            _ => Outcome::Busy,
        }
    };

    match outcome {
        Outcome::Busy => Step::Wait,
        Outcome::Passed => {
            if run.stage + 1 >= run.stages.len() {
                Step::Finish
            } else if cur.approve {
                Step::PauseForApproval { next_stage: run.stage + 1 }
            } else {
                Step::Launch { stage: run.stage + 1, retry: false, failed_terminal: None }
            }
        }
        Outcome::Failed(reason) => {
            if let Some(target) = cur.on_fail.as_deref().map(str::trim).filter(|s| !s.is_empty())
                && run.retries < cur.max_retries
                && let Some(idx) = run.stages.iter().position(|s| s.name == target)
            {
                return Step::Launch { stage: idx, retry: true, failed_terminal: Some(addr.to_string()) };
            }
            Step::Fail { reason, terminal: Some(addr.to_string()) }
        }
    }
}

/// Safe filename slug for stage prompt files across Windows and Unix.
fn slug(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() { "stage".into() } else { trimmed.into() }
}

pub fn render_template(text: &str, run: &WorkflowRun, stage: &StageSpec, workspace_folder: &str, prompt_file: &str) -> String {
    let last_error = if run.last_error.trim().is_empty() { "(none)" } else { run.last_error.trim() };
    text.replace("{task}", &run.task)
        .replace("{run_dir}", &run.run_dir)
        .replace("{prompt_file}", prompt_file)
        .replace("{workspace}", workspace_folder)
        .replace("{stage}", &stage.name)
        .replace("{attempt}", &(run.attempt + 1).to_string())
        .replace("{last_error}", last_error)
}

/// Write the rendered prompt file for an agent stage and return its path.
pub fn write_prompt_file(run: &WorkflowRun, stage_idx: usize, workspace_folder: &str) -> Result<String, String> {
    let stage = run.stages.get(stage_idx).ok_or_else(|| format!("missing stage {stage_idx}"))?;
    let dir = Path::new(&run.run_dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let fname = format!("{:02}-{}.prompt.md", stage_idx + 1, slug(&stage.name));
    let path = dir.join(fname);
    let path_str = path.to_string_lossy().into_owned();
    let body = render_template(&stage.prompt, run, stage, workspace_folder, &path_str);
    std::fs::write(&path, body).map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(path_str)
}

/// Prepare a stage's shell command line, writing `{prompt_file}` on disk for agent stages.
pub fn prepare_stage_command(
    run: &WorkflowRun,
    stage_idx: usize,
    workspace_folder: &str,
    command_override: Option<&str>,
) -> Result<(String, String), String> {
    let stage = run.stages.get(stage_idx).ok_or_else(|| format!("missing stage {stage_idx}"))?;
    let prompt_file = if stage.is_agent() {
        write_prompt_file(run, stage_idx, workspace_folder)?
    } else {
        String::new()
    };
    let raw_cmd = command_override.unwrap_or(&stage.command);
    let cmd = render_template(raw_cmd, run, stage, workspace_folder, &prompt_file);
    Ok((cmd, prompt_file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hc_client::{Status, Terminal, TerminalState};

    fn term(addr: &str, live: bool, exit_code: Option<i32>, state: Option<&str>, turn: u64) -> Terminal {
        Terminal {
            address: addr.into(),
            name: None,
            labels: Default::default(),
            argv: vec![],
            cwd: String::new(),
            state: if live { TerminalState::Live } else { TerminalState::Finished },
            created_ms: 0,
            finished_ms: None,
            cols: 80,
            rows: 24,
            title: String::new(),
            turn,
            status: state.map(|w| Status {
                state: w.into(),
                app: "claude-code".into(),
                kind: None,
                msg: String::new(),
                progress: None,
                title: String::new(),
            }),
            status_ms: None,
            records: Default::default(),
            reported: state.is_some(),
            foreground: None,
            pid: None,
            parent: None,
            template: None,
            keep: false,
            reason: None,
            exit_code,
            signal: None,
        }
    }

    fn sample_run() -> WorkflowRun {
        WorkflowRun {
            id: "r1".into(),
            workspace: "w1".into(),
            tab: "t1".into(),
            task: "add feature".into(),
            run_dir: "/tmp/run".into(),
            stages: WorkflowSpec::default_spec().stages,
            stage: 0,
            pane: None,
            terminal: None,
            agent_pane: None,
            agent_terminal: None,
            agent_command: None,
            verify_pane: None,
            start_turn: 0,
            retries: 0,
            attempt: 0,
            last_error: String::new(),
            status: RunStatus::Running,
            driver: "d1".into(),
            note: String::new(),
        }
    }

    #[test]
    fn default_spec_is_valid() {
        WorkflowSpec::default_spec().validate().unwrap();
    }

    #[test]
    fn validate_catches_bad_on_fail_and_duplicates() {
        let mut s = WorkflowSpec::default_spec();
        s.stages[2].on_fail = Some("nope".into());
        assert!(s.validate().is_err());

        let mut dup = WorkflowSpec::default_spec();
        dup.stages[1].name = "plan".into();
        assert!(dup.validate().is_err());
    }

    #[test]
    fn validate_rejects_empty_stages_and_empty_command_without_prompt() {
        let empty = WorkflowSpec { stages: vec![] };
        assert!(empty.validate().is_err());

        // Agent stage with empty command is valid (reuses the active agent pane).
        let mut s = WorkflowSpec::default_spec();
        s.stages[0].command = String::new();
        assert!(s.validate().is_ok());

        // Shell stage (no prompt) with empty/whitespace command is rejected.
        s.stages[2].command = String::new();
        assert!(s.validate().is_err());
        s.stages[2].command = "   ".into();
        assert!(s.validate().is_err());
    }

    #[test]
    fn next_step_walks_gate_agent_shell_and_retries() {
        let mut run = sample_run();
        let mut set = TerminalSet::new();

        // Stage 0 not launched yet.
        assert_eq!(next_step(&run, &set), Step::Launch { stage: 0, retry: false, failed_terminal: None });

        // Stage 0 (plan, approve=true) launched; unknown in set => Wait.
        run.pane = Some("n1".into());
        run.terminal = Some("t1".into());
        assert_eq!(next_step(&run, &set), Step::Wait);

        // Still working => Wait.
        set.terminals.insert("t1".into(), term("t1", true, None, Some("working"), 0));
        assert_eq!(next_step(&run, &set), Step::Wait);

        // Turn completed => PauseForApproval (since plan.approve == true).
        set.terminals.insert("t1".into(), term("t1", true, None, Some("done"), 1));
        assert_eq!(next_step(&run, &set), Step::PauseForApproval { next_stage: 1 });

        // Stage 1 (code, approve=false) finishes by exiting cleanly => launches stage 2 (verify).
        run.stage = 1;
        run.terminal = Some("t2".into());
        set.terminals.insert("t2".into(), term("t2", false, Some(0), None, 0));
        assert_eq!(next_step(&run, &set), Step::Launch { stage: 2, retry: false, failed_terminal: None });

        // Stage 2 (verify, shell, on_fail="code", max_retries=2) fails => loops back to stage 1.
        run.stage = 2;
        run.terminal = Some("t3".into());
        set.terminals.insert("t3".into(), term("t3", false, Some(1), None, 0));
        assert_eq!(next_step(&run, &set), Step::Launch { stage: 1, retry: true, failed_terminal: Some("t3".into()) });

        // Exhausted retries => Fail.
        run.retries = 2;
        assert!(matches!(next_step(&run, &set), Step::Fail { .. }));

        // Passes with exit code 0 => Finish.
        set.terminals.insert("t3".into(), term("t3", false, Some(0), None, 0));
        assert_eq!(next_step(&run, &set), Step::Finish);
    }

    #[test]
    fn render_template_replaces_placeholders() {
        let mut run = sample_run();
        run.attempt = 1;
        run.last_error = "test failed".into();
        let stage = &run.stages[1];
        let out = render_template("{task}|{run_dir}|{prompt_file}|{attempt}|{last_error}", &run, stage, "/ws", "/p.md");
        assert_eq!(out, "add feature|/tmp/run|/p.md|2|test failed");
    }
}
