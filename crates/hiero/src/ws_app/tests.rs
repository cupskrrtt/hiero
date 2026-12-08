use super::*;
use crate::workspace::apply;
use hc_client::Terminal;

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn ctrl_space() -> KeyEvent {
    KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL)
}

fn add_project(doc: &mut WsDoc, id: &str, name: &str) {
    apply(doc, &WsOp::AddProject { id: id.into(), name: name.into(), root: "/tmp".into() }).unwrap();
}

fn add_ws(doc: &mut WsDoc, project: &str, id: &str, name: &str) {
    let op = WsOp::AddWorkspace {
        project: project.into(),
        id: id.into(),
        name: name.into(),
        folder: "/tmp".into(),
        tab_id: format!("t-{id}"),
        pane_id: format!("n-{id}"),
    };
    apply(doc, &op).unwrap();
}

/// shosha: frontend, backend; solo: main.
fn app() -> WsApp {
    let mut doc = WsDoc::default();
    add_project(&mut doc, "p1", "shosha");
    add_ws(&mut doc, "p1", "w1", "frontend");
    add_ws(&mut doc, "p1", "w2", "backend");
    add_project(&mut doc, "p2", "solo");
    add_ws(&mut doc, "p2", "w3", "main");
    let mut a = WsApp::new(Prefix::Space, None);
    // As if the first snapshot of the terminals had arrived.
    a.synced = true;
    a.on_doc(doc);
    a.actions.clear();
    a
}

fn terminal(addr: &str, live: bool) -> Terminal {
    serde_json::from_value(serde_json::json!({
        "address": addr,
        "state": if live { "live" } else { "finished" },
    }))
    .unwrap()
}

fn labelled_terminal(addr: &str, ws: &str, pane: &str) -> Terminal {
    serde_json::from_value(serde_json::json!({
        "address": addr,
        "state": "live",
        "labels": { "hiero.ws": ws, "hiero.pane": pane },
    }))
    .unwrap()
}

#[test]
fn programs_whose_pane_is_gone_are_ended_after_a_while() {
    let mut a = app();
    open_attached(&mut a, "w1");
    // Its pane is gone; a hidden pane's program; one of a deleted workspace; the open pane's own.
    a.set.terminals.insert("t-orphan".into(), labelled_terminal("t-orphan", "w1", "n-gone"));
    a.set.terminals.insert("t-kept".into(), labelled_terminal("t-kept", "w-deleted", "n-x"));
    a.set.terminals.insert("t-mine".into(), labelled_terminal("t-mine", "w1", "n-w1"));
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SplitPane { pane: "n-w1".into(), dir: Dir::Horizontal, new_id: "n-hid".into() }).unwrap();
    apply(&mut doc, &WsOp::HideOthers { pane: "n-w1".into() }).unwrap();
    a.on_doc(doc);
    a.set.terminals.insert("t-hidden".into(), labelled_terminal("t-hidden", "w1", "n-hid"));
    a.actions.clear();
    let t0 = Instant::now();
    a.sweep_orphans(t0);
    assert!(!a.actions.iter().any(|x| matches!(x, Action::Kill(_))), "not at once: {:?}", a.actions);
    a.sweep_orphans(t0 + ORPHAN_AFTER);
    let kills: Vec<_> = a.actions.iter().filter_map(|x| if let Action::Kill(v) = x { Some(v.clone()) } else { None }).collect();
    assert_eq!(kills, vec![vec!["t-orphan".to_string()]]);
}

fn finished(addr: &str, reason: &str, code: Option<i32>) -> Terminal {
    serde_json::from_value(serde_json::json!({
        "address": addr,
        "state": "finished",
        "reason": reason,
        "exit_code": code,
    }))
    .unwrap()
}

/// Open `ws` and answer every attach/start as if it worked: each pane gets
/// terminal `t-<pane>`. The actions are cleared afterwards.
fn open_attached(a: &mut WsApp, ws: &str) {
    a.open_workspace(ws);
    attach_pending(a);
}

fn attach_pending(a: &mut WsApp) {
    for act in std::mem::take(&mut a.actions) {
        if let Action::Open { plan, attempt, cols, rows } = act {
            let pane = plan.pane().to_string();
            a.on_opened(&pane, attempt, Ok((format!("t-{pane}"), cols, rows)));
        }
    }
    // Resizes caused by the attaches themselves are not interesting.
    a.actions.clear();
}

fn opens(a: &mut WsApp) -> Vec<Plan> {
    std::mem::take(&mut a.actions)
        .into_iter()
        .filter_map(|x| match x {
            Action::Open { plan, .. } => Some(plan),
            _ => None,
        })
        .collect()
}

fn ids(a: &WsApp) -> Vec<String> {
    a.rows().iter().map(|r| r.id().to_string()).collect()
}

fn only_update(a: &mut WsApp) -> Vec<WsOp> {
    let mut acts = std::mem::take(&mut a.actions);
    assert_eq!(acts.len(), 1, "{acts:?}");
    match acts.remove(0) {
        Action::Update(ops) => ops,
        other => panic!("{other:?}"),
    }
}

#[test]
fn first_load_lands_on_the_sidebar_at_the_first_row() {
    let a = app();
    assert_eq!(a.focus, Focus::Sidebar);
    assert_eq!(a.sel, "p1");
    assert_eq!(ids(&a), ["p1", "w1", "w2", "p2", "w3"]);
}

#[test]
fn navigation_skips_collapsed_workspaces() {
    let mut a = app();
    a.on_key(key('j'));
    assert_eq!(a.sel, "w1");
    // Collapse shosha from inside: the cursor jumps to the project.
    a.on_key(key('z'));
    assert_eq!(a.sel, "p1");
    let ops = only_update(&mut a);
    assert_eq!(ops, [WsOp::SetCollapsed { id: "p1".into(), collapsed: true }]);
    // The doc comes back collapsed.
    let mut doc = a.doc.clone();
    apply(&mut doc, &ops[0]).unwrap();
    a.on_doc(doc);
    assert_eq!(ids(&a), ["p1", "p2", "w3"]);
    a.on_key(key('j'));
    assert_eq!(a.sel, "p2");
    a.on_key(key('G'));
    assert_eq!(a.sel, "w3");
    a.on_key(key('j'));
    assert_eq!(a.sel, "w3", "stays at the end");
    a.on_key(key('g'));
    assert_eq!(a.sel, "p1");
    // Enter on a project toggles it.
    a.on_key(code(KeyCode::Enter));
    assert_eq!(only_update(&mut a), [WsOp::SetCollapsed { id: "p1".into(), collapsed: false }]);
}

#[test]
fn cursor_moves_off_a_row_that_disappears() {
    let mut a = app();
    a.sel = "w2".into();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::DeleteWorkspace { id: "w2".into() }).unwrap();
    a.on_doc(doc);
    assert_eq!(a.sel, "p1");
}

#[test]
fn prefix_then_key() {
    let mut a = app();
    a.focus = Focus::Workspace;
    assert_eq!(a.on_key(ctrl_space()), None);
    assert!(a.armed);
    assert_eq!(a.on_key(key('w')), None);
    assert!(!a.armed);
    assert_eq!(a.focus, Focus::Sidebar);

    // NUL arrives as Null in some terminals.
    a.on_key(code(KeyCode::Null));
    assert!(a.armed);
    a.on_key(key('w'));
    assert_eq!(a.focus, Focus::Workspace, "w toggles");

    a.on_key(ctrl_space());
    a.on_key(key('?'));
    assert!(matches!(a.dialog, Some(Dialog::Help(_))));
    a.on_key(key('x'));
    assert!(a.dialog.is_none());

    a.on_key(ctrl_space());
    a.on_key(key('q'));
    assert!(a.quit);
}

#[test]
fn double_prefix_passes_through_and_esc_cancels() {
    let mut a = app();
    a.focus = Focus::Workspace;
    // Nothing to type into yet.
    a.on_key(ctrl_space());
    assert_eq!(a.on_key(ctrl_space()), None);
    open_attached(&mut a, "w1");
    a.on_key(ctrl_space());
    assert_eq!(a.on_key(ctrl_space()), Some(Out::Bytes(vec![0])));
    assert!(!a.armed);

    a.on_key(ctrl_space());
    assert_eq!(a.on_key(code(KeyCode::Esc)), None);
    assert!(!a.armed && !a.quit && a.dialog.is_none());
    // After Esc, `q` is a plain key for the program again.
    assert_eq!(a.on_key(key('q')), Some(Out::Key(key('q'))));
    assert!(!a.quit);

    // A different prefix.
    let mut b = WsApp::new(Prefix::Ctrl('b'), None);
    b.synced = true;
    b.on_doc(a.doc.clone());
    open_attached(&mut b, "w1");
    b.focus = Focus::Workspace;
    assert_eq!(b.on_key(ctrl_space()), Some(Out::Key(ctrl_space())), "ctrl+space is no prefix now");
    b.on_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
    assert!(b.armed);
    assert_eq!(b.on_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)), Some(Out::Bytes(vec![2])));
}

#[test]
fn workspace_focus_passes_keys_only_to_a_live_pane() {
    let mut a = app();
    a.focus = Focus::Workspace;
    assert_eq!(a.on_key(key('x')), None, "nothing open");
    open_attached(&mut a, "w1");
    assert_eq!(a.on_key(key('x')), Some(Out::Key(key('x'))));
    // The sidebar's keys are not special in the workspace.
    assert_eq!(a.on_key(key('q')), Some(Out::Key(key('q'))));
    assert!(!a.quit);
    a.slots.get_mut("n-w1").unwrap().view.as_mut().unwrap().ended = Some("exited".into());
    assert_eq!(a.on_key(key('x')), None);
}

#[test]
fn focus_switching() {
    let mut a = app();
    a.on_key(code(KeyCode::Tab));
    assert_eq!(a.focus, Focus::Workspace);
    a.on_key(ctrl_space());
    a.on_key(key('w'));
    assert_eq!(a.focus, Focus::Sidebar);
    a.on_key(key('l'));
    assert_eq!(a.focus, Focus::Workspace);
    a.focus = Focus::Sidebar;
    a.on_key(code(KeyCode::Esc));
    assert_eq!(a.focus, Focus::Workspace);
}

fn type_text(a: &mut WsApp, text: &str) {
    for c in text.chars() {
        a.on_key(if c == '\n' { code(KeyCode::Enter) } else { key(c) });
    }
}

fn ctrl_s() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)
}

fn env_of(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
    kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// n-w1 (p1) and n-w2 (p1) each with a terminal, in the set as live.
fn with_running_panes(a: &mut WsApp) {
    let mut doc = a.doc.clone();
    for (pane, t) in [("n-w1", "t1"), ("n-w2", "t2"), ("n-w3", "t3")] {
        apply(&mut doc, &WsOp::SetTerminal { pane: pane.into(), terminal: Some(t.into()) }).unwrap();
        a.set.terminals.insert(t.into(), terminal(t, true));
    }
    a.on_doc(doc);
    a.actions.clear();
}

#[test]
fn the_env_form_saves_lines_and_names_a_bad_one() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetProjectEnv { id: "p1".into(), env: env_of(&[("OLD", "1")]) }).unwrap();
    a.on_doc(doc);

    // From a workspace row: its project's env, prefilled.
    a.sel = "w1".into();
    a.on_key(key('e'));
    let Some(Dialog::Form(f)) = &a.dialog else { panic!() };
    assert_eq!(f.fields[0].input.value(), "OLD=1");
    // Enter adds a line instead of saving.
    type_text(&mut a, "\nA=1\n# note\nB=x=y");
    assert!(a.dialog.is_some() && a.actions.is_empty());
    a.on_key(ctrl_s());
    assert!(a.dialog.is_none());
    assert_eq!(
        only_update(&mut a),
        [WsOp::SetProjectEnv { id: "p1".into(), env: env_of(&[("OLD", "1"), ("A", "1"), ("B", "x=y")]) }]
    );

    // A bad line keeps the form open and says which.
    a.sel = "p2".into();
    a.on_key(key('e'));
    type_text(&mut a, "A=1\noops");
    a.on_key(ctrl_s());
    let Some(Dialog::Form(f)) = &a.dialog else { panic!("closed") };
    assert!(f.error.as_deref().unwrap().starts_with("line 2:"));
    assert!(a.actions.is_empty());
    a.on_key(code(KeyCode::Esc));
    assert!(a.dialog.is_none());

    // The prefix key reaches it too.
    a.sel = "p2".into();
    a.on_key(ctrl_space());
    a.on_key(key('e'));
    let Some(Dialog::Form(f)) = &a.dialog else { panic!() };
    assert!(f.title.contains("solo"));
}

#[test]
fn running_panes_picks_only_running_terminals_of_the_project() {
    let mut a = app();
    let mut doc = a.doc.clone();
    // A hidden pane (live), and one whose terminal the core doesn't know.
    apply(&mut doc, &WsOp::SplitPane { pane: "n-w1".into(), dir: Dir::Horizontal, new_id: "n-w1b".into() }).unwrap();
    apply(&mut doc, &WsOp::RenamePane { pane: "n-w1b".into(), name: Some("logs".into()) }).unwrap();
    for (pane, t) in [("n-w1", "t1"), ("n-w1b", "t5")] {
        apply(&mut doc, &WsOp::SetTerminal { pane: pane.into(), terminal: Some(t.into()) }).unwrap();
    }
    apply(&mut doc, &WsOp::HideOthers { pane: "n-w1".into() }).unwrap();
    apply(&mut doc, &WsOp::SplitPane { pane: "n-w1".into(), dir: Dir::Horizontal, new_id: "n-w1c".into() }).unwrap();
    for (pane, t) in [("n-w1c", "gone"), ("n-w2", "t2"), ("n-w3", "t3")] {
        apply(&mut doc, &WsOp::SetTerminal { pane: pane.into(), terminal: Some(t.into()) }).unwrap();
    }
    a.set.terminals.insert("t1".into(), terminal("t1", true));
    a.set.terminals.insert("t5".into(), terminal("t5", true));
    a.set.terminals.insert("t2".into(), finished("t2", "exited", Some(0)));
    a.set.terminals.insert("t3".into(), terminal("t3", true));

    let got = running_panes(&doc, &a.set, "p1", None);
    let ids: Vec<&str> = got.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["n-w1", "n-w1b"], "ended, missing and other projects are left out");
    assert_eq!(got[1].1, "frontend › shell › logs");
    // Hiero's own terminal is never restarted.
    assert_eq!(running_panes(&doc, &a.set, "p1", Some("t1")).len(), 1);
    // Panes of several workspaces count.
    a.set.terminals.insert("t2".into(), terminal("t2", true));
    assert_eq!(running_panes(&doc, &a.set, "p1", None).len(), 3);
    assert_eq!(running_panes(&doc, &a.set, "nope", None), vec![]);
}

#[test]
fn a_changed_env_offers_a_restart_and_yes_restarts_each_pane() {
    let mut a = app();
    with_running_panes(&mut a);
    a.sel = "p1".into();
    a.on_key(key('e'));
    type_text(&mut a, "A=1");
    a.on_key(ctrl_s());
    let ops = only_update(&mut a);
    // Nothing is asked until the document shows the new env.
    assert!(a.dialog.is_none());
    let mut doc = a.doc.clone();
    for op in &ops {
        apply(&mut doc, op).unwrap();
    }
    a.on_doc(doc);
    let Some(Dialog::Confirm { kind, message }) = &a.dialog else { panic!("no prompt") };
    assert_eq!(*kind, ConfirmKind::RestartEnv(vec!["n-w1".into(), "n-w2".into()]));
    assert!(message.starts_with("Restart 2 terminals in shosha to apply the new env?"), "{message}");
    assert!(message.contains("frontend › shell › shell") && message.contains("backend › shell › shell"), "{message}");

    // No: nothing happens.
    a.on_key(key('n'));
    assert!(a.dialog.is_none() && a.actions.is_empty());

    // Yes (asked again by hand): each pane is detached, started with the env, and its old terminal killed.
    a.dialog = Some(Dialog::Confirm { kind: ConfirmKind::RestartEnv(vec!["n-w1".into(), "n-w2".into()]), message: String::new() });
    a.on_key(key('y'));
    let starts: Vec<(&str, &str)> = a
        .actions
        .iter()
        .filter_map(|x| match x {
            Action::Start { pane, params } => Some((pane.as_str(), params.env["A"].as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(starts, [("n-w1", "1"), ("n-w2", "1")], "{:?}", a.actions);
    let kills: Vec<&Vec<String>> = a.actions.iter().filter_map(|x| if let Action::Kill(v) = x { Some(v) } else { None }).collect();
    assert_eq!(kills, [&vec!["t1".to_string()], &vec!["t2".to_string()]]);
    assert_eq!(a.actions.iter().filter(|x| matches!(x, Action::Detach(_))).count(), 2);
}

#[test]
fn restarting_a_pane_on_screen_opens_a_fresh_terminal_there() {
    let mut a = app();
    with_running_panes(&mut a);
    open_attached(&mut a, "w1");
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetProjectEnv { id: "p1".into(), env: env_of(&[("A", "1")]) }).unwrap();
    a.on_doc(doc);
    a.dialog = None;
    a.restart_panes(&["n-w1".to_string()]);
    let Some(Action::Open { plan: Plan::Start { pane, params }, .. }) =
        a.actions.iter().find(|x| matches!(x, Action::Open { .. }))
    else {
        panic!("{:?}", a.actions)
    };
    assert_eq!((pane.as_str(), params.env["A"].as_str()), ("n-w1", "1"));
    assert!(a.actions.iter().any(|x| matches!(x, Action::Kill(v) if v == &["t1".to_string()])));
}

#[test]
fn no_restart_is_offered_without_a_change_or_a_running_terminal() {
    let mut a = app();
    // Changed, but nothing runs.
    a.sel = "p1".into();
    a.on_key(key('e'));
    type_text(&mut a, "A=1");
    a.on_key(ctrl_s());
    let mut doc = a.doc.clone();
    for op in only_update(&mut a) {
        apply(&mut doc, &op).unwrap();
    }
    a.on_doc(doc);
    assert!(a.dialog.is_none());

    // Running, but saved as it was.
    with_running_panes(&mut a);
    a.on_key(key('e'));
    a.on_key(ctrl_s());
    a.actions.clear();
    let doc = a.doc.clone();
    a.on_doc(doc);
    assert!(a.dialog.is_none());
}

#[test]
fn plan_passes_project_env_but_hiero_vars_win() {
    let mut a = app();
    let pid = a.doc.workspace("w1").unwrap().0.id.clone();
    let env = [("FOO", "bar"), (ENV_PANE, "evil"), (ENV_WS, "evil")]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    apply(&mut a.doc, &WsOp::SetProjectEnv { id: pid, env }).unwrap();
    let Some(Plan::Start { params, .. }) = plan(&a.doc, &a.set, "w1", "n-w1", false) else { panic!() };
    assert_eq!(params.env["FOO"], "bar");
    assert_eq!(params.env[ENV_PANE], "n-w1");
    assert_eq!(params.env[ENV_WS], "w1");
}

#[test]
fn plan_attaches_to_a_live_terminal_and_starts_otherwise() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w1".into(), terminal: Some("t9".into()) }).unwrap();
    apply(&mut doc, &WsOp::SetCommand { pane: "n-w2".into(), command: Some("nvim .".into()) }).unwrap();
    a.doc = doc;

    // Recorded but not in the set: start.
    let Some(Plan::Start { pane, params }) = plan(&a.doc, &a.set, "w1", "n-w1", false) else { panic!() };
    assert_eq!(pane, "n-w1");
    assert_eq!(params.cwd.as_deref(), Some("/tmp"));
    assert_eq!(params.line, None);
    assert_eq!(params.labels[LABEL_WS], "w1");
    assert_eq!(params.labels[LABEL_PANE], "n-w1");
    assert_eq!(params.labels[LABEL_PROJECT], "shosha");
    // The pane can tell it is inside Hiero.
    assert_eq!(params.env[ENV_PANE], "n-w1");
    assert_eq!(params.env[ENV_WS], "w1");

    // Finished on its own: shown as ended, not started again...
    a.set.terminals.insert("t9".into(), finished("t9", "exited", Some(0)));
    assert!(matches!(plan(&a.doc, &a.set, "w1", "n-w1", false), Some(Plan::Ended { why, .. }) if why == "exited (code 0)"));
    // ...unless a fresh one is asked for (Enter).
    assert!(matches!(plan(&a.doc, &a.set, "w1", "n-w1", true), Some(Plan::Start { .. })));
    // Finished because the system went down: start again.
    a.set.terminals.insert("t9".into(), finished("t9", "server_stop", None));
    assert!(matches!(plan(&a.doc, &a.set, "w1", "n-w1", false), Some(Plan::Start { .. })));

    // Live: attach, unless a fresh one is asked for.
    a.set.terminals.insert("t9".into(), terminal("t9", true));
    assert!(matches!(plan(&a.doc, &a.set, "w1", "n-w1", false), Some(Plan::Attach { addr, .. }) if addr == "t9"));
    assert!(matches!(plan(&a.doc, &a.set, "w1", "n-w1", true), Some(Plan::Start { .. })));

    // A pane with a command starts it through the shell line.
    let Some(Plan::Start { params, .. }) = plan(&a.doc, &a.set, "w2", "n-w2", false) else { panic!() };
    assert_eq!(params.line.as_deref(), Some("nvim ."));
    assert!(plan(&a.doc, &a.set, "nope", "n-w1", false).is_none());
}

#[test]
fn a_pane_starts_in_its_last_folder_or_the_workspace_folder_if_that_is_gone() {
    let mut a = app();
    let here = std::env::temp_dir().to_string_lossy().into_owned();
    let gone = std::env::temp_dir().join("hiero-no-such-dir-4f1c").to_string_lossy().into_owned();
    apply(&mut a.doc, &WsOp::SetCwd { pane: "n-w1".into(), cwd: Some(here.clone()) }).unwrap();
    let Some(Plan::Start { params, .. }) = plan(&a.doc, &a.set, "w1", "n-w1", false) else { panic!() };
    assert_eq!(params.cwd.as_deref(), Some(here.as_str()));
    apply(&mut a.doc, &WsOp::SetCwd { pane: "n-w1".into(), cwd: Some(gone) }).unwrap();
    let Some(Plan::Start { params, .. }) = plan(&a.doc, &a.set, "w1", "n-w1", false) else { panic!() };
    assert_eq!(params.cwd.as_deref(), Some("/tmp"));
}

#[test]
fn hiero_never_attaches_to_its_own_terminal() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w1".into(), terminal: Some("t9".into()) }).unwrap();
    a.doc = doc;
    a.set.terminals.insert("t9".into(), terminal("t9", true));
    a.self_addr = Some("t9".into());

    a.sel = "w1".into();
    a.on_key(code(KeyCode::Enter));
    assert_eq!(a.open.as_deref(), Some("w1"));
    assert!(!a.actions.iter().any(|x| matches!(x, Action::Open { .. })), "no attach to itself");
    let ended = a.slots["n-w1"].view.as_ref().and_then(|v| v.ended.clone());
    assert_eq!(ended.as_deref(), Some("this is Hiero itself"));

    // Another Hiero's terminal is fine to attach.
    a.self_addr = Some("t1".into());
    a.sel = "w2".into();
    a.focus = Focus::Sidebar;
    a.on_key(code(KeyCode::Enter));
    a.sel = "w1".into();
    a.focus = Focus::Sidebar;
    a.on_key(code(KeyCode::Enter));
    assert!(a.actions.iter().any(|x| matches!(x, Action::Open { plan: Plan::Attach { addr, .. }, .. } if addr == "t9")));
}

#[test]
fn opening_switches_and_ignores_repeats() {
    let mut a = app();
    a.sel = "w1".into();
    a.on_key(code(KeyCode::Enter));
    assert_eq!(a.open.as_deref(), Some("w1"));
    assert_eq!(a.focus, Focus::Workspace);
    assert!(matches!(a.actions[..], [Action::Open { plan: Plan::Start { .. }, .. }]));
    a.actions.clear();

    // Still opening: Enter again must not start a second terminal.
    a.focus = Focus::Sidebar;
    a.on_key(code(KeyCode::Enter));
    assert!(a.actions.is_empty());

    let attempt = a.slots["n-w1"].attempt;
    assert!(a.on_opened("n-w1", attempt, Ok(("t1".into(), 98, 26))));
    a.actions.clear();
    a.focus = Focus::Sidebar;
    a.on_key(code(KeyCode::Enter));
    assert!(a.actions.is_empty());

    // Another workspace: the running pane of the old one keeps its stream.
    a.sel = "w2".into();
    a.focus = Focus::Sidebar;
    a.on_key(code(KeyCode::Enter));
    assert_eq!(a.open.as_deref(), Some("w2"));
    assert!(matches!(&a.actions[..], [Action::Open { plan, .. }] if plan.pane() == "n-w2"), "{:?}", a.actions);
    assert!(a.slots.contains_key("n-w2") && a.slots["n-w1"].view.is_some());

    // Back while w2 is still opening: that one is dropped, and a late
    // attach for it is refused (so the caller closes it).
    let opening = a.slots["n-w2"].attempt;
    a.actions.clear();
    a.sel = "w1".into();
    a.focus = Focus::Sidebar;
    a.on_key(code(KeyCode::Enter));
    assert!(matches!(&a.actions[..], [Action::Detach(p)] if p == "n-w2"), "{:?}", a.actions);
    assert!(!a.slots.contains_key("n-w2"));
    assert!(!a.on_opened("n-w2", opening, Ok(("t2".into(), 98, 26))));
}

#[test]
fn a_late_answer_for_an_older_attempt_is_refused() {
    let mut a = app();
    a.open_workspace("w1");
    let first = a.slots["n-w1"].attempt;
    a.actions.clear();
    a.open_workspace("w2");
    a.open_workspace("w1");
    // The first start is still underway, so no second terminal is started.
    assert!(!a.slots.contains_key("n-w1"));
    assert_eq!(opens(&mut a).len(), 1, "only w2's pane");
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w1".into(), terminal: Some("t1".into()) }).unwrap();
    a.set.terminals.insert("t1".into(), terminal("t1", true));
    assert!(!a.on_opened("n-w1", first, Ok(("t1".into(), 10, 5))), "stale: the stream is closed");
    // Now that the start finished, the pane opens again, attaching this time.
    a.on_doc(doc);
    let again = opens(&mut a);
    assert!(matches!(&again[..], [Plan::Attach { addr, .. }] if addr == "t1"), "{again:?}");
}

#[test]
fn a_pane_whose_terminal_was_cleared_in_the_document_starts_again() {
    let mut a = app();
    open_attached(&mut a, "w1");
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w1".into(), terminal: Some("t-n-w1".into()) }).unwrap();
    a.on_doc(doc.clone());
    a.set.terminals.insert("t-n-w1".into(), terminal("t1", true));
    a.actions.clear();
    // The pane may show no terminal at all, e.g. its open failed because the old one had ended.
    let slot = a.slots.get_mut("n-w1").unwrap();
    (slot.view, slot.error) = (None, Some("t-n-w1 has finished".into()));
    // From the CLI: a new command and no terminal.
    apply(&mut doc, &WsOp::SetCommand { pane: "n-w1".into(), command: Some("make run".into()) }).unwrap();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w1".into(), terminal: None }).unwrap();
    a.on_doc(doc);
    let [Action::Detach(old), Action::Open { plan: Plan::Start { pane, params }, .. }] = &a.actions[..] else {
        panic!("{:?}", a.actions)
    };
    assert_eq!((old.as_str(), pane.as_str(), params.line.as_deref()), ("n-w1", "n-w1", Some("make run")));
}

#[test]
fn enter_restarts_an_ended_pane() {
    let mut a = app();
    open_attached(&mut a, "w1");
    a.focus = Focus::Workspace;
    a.slots.get_mut("n-w1").unwrap().view.as_mut().unwrap().ended = Some("exited (code 0)".into());
    a.on_key(code(KeyCode::Enter));
    let [Action::Detach(old), Action::Open { plan: Plan::Start { pane, .. }, .. }] = &a.actions[..] else {
        panic!("{:?}", a.actions)
    };
    assert_eq!((old.as_str(), pane.as_str()), ("n-w1", "n-w1"));
    // A second Enter while it starts does nothing.
    a.actions.clear();
    a.on_key(code(KeyCode::Enter));
    assert!(a.actions.is_empty());
}

#[test]
fn deleting_the_open_workspace_closes_its_panes() {
    let mut a = app();
    open_attached(&mut a, "w1");
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::DeleteWorkspace { id: "w1".into() }).unwrap();
    a.on_doc(doc);
    assert!(a.open.is_none() && a.slots.is_empty());
    assert!(matches!(&a.actions[..], [Action::Detach(p)] if p == "n-w1"));
}

#[test]
fn restore_reopens_the_remembered_workspace_once() {
    let mut a = WsApp::new(Prefix::Space, Some("w2".into()));
    let mut doc = WsDoc::default();
    add_project(&mut doc, "p1", "shosha");
    add_ws(&mut doc, "p1", "w2", "backend");
    a.on_doc(doc.clone());
    assert_eq!((a.open.as_deref(), a.focus), (Some("w2"), Focus::Workspace));
    let mut b = WsApp::new(Prefix::Space, Some("gone".into()));
    b.on_doc(doc);
    assert_eq!((b.open.as_deref(), b.focus), (None, Focus::Sidebar));
}

#[test]
fn reorder_rename_delete_make_the_right_ops() {
    let mut a = app();
    a.sel = "w2".into();
    a.on_key(key('K'));
    assert_eq!(only_update(&mut a), [WsOp::MoveWorkspace { id: "w2".into(), dir: Move::Up }]);
    a.sel = "p1".into();
    a.on_key(key('J'));
    assert_eq!(only_update(&mut a), [WsOp::MoveProject { id: "p1".into(), dir: Move::Down }]);

    // Rename a workspace.
    a.sel = "w1".into();
    a.on_key(key('r'));
    let Some(Dialog::Form(f)) = &a.dialog else { panic!() };
    assert_eq!(f.fields[0].input.value(), "frontend");
    for _ in 0..8 {
        a.on_key(code(KeyCode::Backspace));
    }
    for c in "web".chars() {
        a.on_key(key(c));
    }
    a.on_key(code(KeyCode::Enter));
    assert!(a.dialog.is_none());
    assert_eq!(only_update(&mut a), [WsOp::RenameWorkspace { id: "w1".into(), name: "web".into() }]);

    // A clash shows inside the dialog and nothing is sent.
    a.sel = "p1".into();
    a.on_key(key('r'));
    for _ in 0..6 {
        a.on_key(code(KeyCode::Backspace));
    }
    for c in "solo".chars() {
        a.on_key(key(c));
    }
    a.on_key(code(KeyCode::Enter));
    let Some(Dialog::Form(f)) = &a.dialog else { panic!("dialog closed") };
    assert!(f.error.as_deref().unwrap().contains("already exists"));
    assert!(a.actions.is_empty());
    a.on_key(code(KeyCode::Esc));

    // Delete asks first and says terminals survive.
    a.sel = "w3".into();
    a.on_key(key('D'));
    let Some(Dialog::Confirm { message, .. }) = &a.dialog else { panic!() };
    assert!(message.contains("keep them running"));
    a.on_key(key('x'));
    assert!(a.dialog.is_some(), "other keys don't answer");
    a.on_key(key('n'));
    assert!(a.dialog.is_none() && a.actions.is_empty());
    a.on_key(key('D'));
    a.on_key(key('y'));
    assert_eq!(only_update(&mut a), [WsOp::DeleteWorkspace { id: "w3".into() }]);
    a.sel = "p2".into();
    a.on_key(key('D'));
    a.on_key(key('y'));
    assert_eq!(only_update(&mut a), [WsOp::DeleteProject { id: "p2".into() }]);
}

#[test]
fn add_forms_validate_the_folder_and_open_the_new_workspace() {
    let mut a = app();
    a.sel = "w2".into();
    a.on_key(key('a'));
    let Some(Dialog::Form(f)) = &a.dialog else { panic!() };
    assert_eq!(f.fields[1].input.value(), "/tmp", "folder defaults to the project root");
    for c in "api".chars() {
        a.on_key(key(c));
    }
    a.on_key(code(KeyCode::Tab));
    a.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    for c in "/definitely/not/here".chars() {
        a.on_key(key(c));
    }
    a.on_key(code(KeyCode::Enter));
    let Some(Dialog::Form(f)) = &a.dialog else { panic!("closed") };
    assert!(f.error.as_deref().unwrap().contains("no such folder"));
    assert!(a.actions.is_empty());

    a.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    for c in std::env::temp_dir().to_string_lossy().chars() {
        a.on_key(key(c));
    }
    a.on_key(code(KeyCode::Enter));
    let ops = only_update(&mut a);
    let [WsOp::AddWorkspace { project, id, name, folder, .. }] = &ops[..] else { panic!("{ops:?}") };
    assert_eq!((project.as_str(), name.as_str()), ("p1", "api"));
    assert!(std::path::Path::new(folder).is_absolute() && !folder.starts_with(r"\\?\"), "{folder}");

    // When the doc comes back the new workspace opens with focus.
    let mut doc = a.doc.clone();
    apply(&mut doc, &ops[0]).unwrap();
    a.on_doc(doc);
    assert_eq!(a.open.as_deref(), Some(id.as_str()));
    assert_eq!((a.sel.as_str(), a.focus), (id.as_str(), Focus::Workspace));
}

#[test]
fn add_workspace_needs_a_project() {
    let mut a = WsApp::new(Prefix::Space, None);
    a.on_key(key('a'));
    assert!(a.dialog.is_none());
    assert!(a.current_flash().is_some_and(|(m, e)| e && m.contains("project")));
    a.on_key(key('A'));
    assert!(matches!(a.dialog, Some(Dialog::Form(_))));
}

#[test]
fn status_alerts_fire_on_change_only() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w2".into(), terminal: Some("t5".into()) }).unwrap();
    a.on_doc(doc);
    let mut t = terminal("t5", true);
    a.set.terminals.insert("t5".into(), t.clone());
    a.synced = true;
    assert!(a.status_alerts().is_empty());
    t.status = Some(hc_client::Status {
        state: "blocked".into(),
        app: String::new(),
        kind: Some("permission".into()),
        msg: String::new(),
        progress: None,
        title: String::new(),
    });
    a.set.terminals.insert("t5".into(), t);
    assert_eq!(a.ws_status("w2"), WsStatus::Attention);
    assert_eq!(a.project_status("p1"), WsStatus::Attention);
    assert_eq!(a.attention(), Some(("shosha".into(), "backend".into())));
    let alerts = a.status_alerts();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].what, "blocked");
    assert!(alerts[0].body.contains("shosha › backend"));
    assert!(a.status_alerts().is_empty(), "same state, no second alert");
}

// ---- W3: tabs and splits ----------------------------------------------------

fn prefix_key(a: &mut WsApp, k: KeyEvent) -> Option<Out> {
    a.on_key(ctrl_space());
    a.on_key(k)
}

fn pk(a: &mut WsApp, c: char) {
    assert_eq!(prefix_key(a, key(c)), None);
}

/// Take the pending updates, apply them to the document, and deliver it back.
fn commit(a: &mut WsApp) -> Vec<WsOp> {
    let mut ops = Vec::new();
    let mut rest = Vec::new();
    for act in std::mem::take(&mut a.actions) {
        match act {
            Action::Update(o) | Action::UpdateThenKill { ops: o, .. } => ops.extend(o),
            other => rest.push(other),
        }
    }
    let mut doc = a.doc.clone();
    for op in &ops {
        apply(&mut doc, op).unwrap();
    }
    a.actions = rest;
    a.on_doc(doc);
    ops
}

/// w1 open and attached, focus in the workspace.
fn open_w1() -> WsApp {
    let mut a = app();
    open_attached(&mut a, "w1");
    a.focus = Focus::Workspace;
    a
}

fn focused(a: &WsApp) -> String {
    a.focused_pane().unwrap()
}

/// `n-w1` | (`b` over `c`), all attached; focus on `c` after the splits.
fn three_panes() -> WsApp {
    let mut a = open_w1();
    pk(&mut a, 'v');
    commit(&mut a);
    let b = focused(&a);
    attach_pending(&mut a);
    pk(&mut a, 's');
    commit(&mut a);
    attach_pending(&mut a);
    assert_ne!(b, focused(&a));
    a
}

fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect::new(x, y, w, h)
}

#[test]
fn neighbor_picks_the_nearest_overlapping_pane() {
    // A B C in a row: the nearest wins.
    let row = vec![("a".to_string(), rect(0, 0, 10, 10)), ("b".into(), rect(10, 0, 10, 10)), ("c".into(), rect(20, 0, 10, 10))];
    assert_eq!(neighbor(&row, "a", Nav::Right).as_deref(), Some("b"));
    assert_eq!(neighbor(&row, "c", Nav::Left).as_deref(), Some("b"));
    assert_eq!(neighbor(&row, "a", Nav::Left), None);
    assert_eq!(neighbor(&row, "a", Nav::Up), None);
    assert_eq!(neighbor(&row, "a", Nav::Down), None);
    assert_eq!(neighbor(&row, "zzz", Nav::Down), None);

    // Uneven: a tall left pane next to two stacked ones of different heights.
    let l = vec![("l".to_string(), rect(0, 0, 50, 40)), ("r1".into(), rect(50, 0, 50, 10)), ("r2".into(), rect(50, 10, 50, 30))];
    assert_eq!(neighbor(&l, "l", Nav::Right).as_deref(), Some("r2"), "most overlap");
    assert_eq!(neighbor(&l, "r1", Nav::Left).as_deref(), Some("l"));
    assert_eq!(neighbor(&l, "r2", Nav::Up).as_deref(), Some("r1"));
    assert_eq!(neighbor(&l, "r1", Nav::Down).as_deref(), Some("r2"));
    assert_eq!(neighbor(&l, "r2", Nav::Right), None);

    // Equal overlap: the first one (top / left).
    let even = vec![("l".to_string(), rect(0, 0, 50, 40)), ("t".into(), rect(50, 0, 50, 20)), ("u".into(), rect(50, 20, 50, 20))];
    assert_eq!(neighbor(&even, "l", Nav::Right).as_deref(), Some("t"));

    // Staggered columns: moving down from the wide pane needs an overlap.
    let st = vec![
        ("top".to_string(), rect(0, 0, 100, 10)),
        ("x".into(), rect(0, 10, 30, 30)),
        ("y".into(), rect(30, 10, 70, 30)),
    ];
    assert_eq!(neighbor(&st, "top", Nav::Down).as_deref(), Some("y"));
    assert_eq!(neighbor(&st, "x", Nav::Right).as_deref(), Some("y"));
    assert_eq!(neighbor(&st, "y", Nav::Up).as_deref(), Some("top"));
}

#[test]
fn focus_keys_follow_the_layout_and_persist() {
    let mut a = three_panes();
    let c = focused(&a);
    let ids: Vec<String> = a.active().unwrap().1.layout.panes().iter().map(|p| p.id.clone()).collect();
    // a | (b over c), focus on c.
    assert_eq!(ids[0], "n-w1");
    let b = ids[1].clone();
    pk(&mut a, 'k');
    assert_eq!(focused(&a), b, "up from c");
    assert!(matches!(&a.actions[..], [Action::Update(ops)] if ops == &[WsOp::SetFocus { pane: b.clone() }]));
    a.actions.clear();
    pk(&mut a, 'h');
    assert_eq!(focused(&a), "n-w1");
    a.actions.clear();
    pk(&mut a, 'k');
    assert_eq!(focused(&a), "n-w1", "nothing above: stays");
    assert!(a.actions.is_empty(), "no edit when nothing moves");
    // Arrow keys do the same.
    assert_eq!(prefix_key(&mut a, code(KeyCode::Right)), None);
    assert!(focused(&a) == b || focused(&a) == c);
    let now = focused(&a);
    a.on_key(ctrl_space());
    a.on_key(code(KeyCode::Down));
    assert_ne!(focused(&a), "n-w1");
    let _ = now;
    // The focus change is not a layout change: no pane opens or closes.
    assert!(a.actions.iter().all(|x| matches!(x, Action::Update(_))));
}

#[test]
fn split_and_tab_keys_make_the_right_ops() {
    let mut a = open_w1();
    pk(&mut a, 'v');
    let ops = commit(&mut a);
    let [WsOp::SplitPane { pane, dir, new_id }] = &ops[..] else { panic!("{ops:?}") };
    assert_eq!((pane.as_str(), *dir), ("n-w1", Dir::Horizontal));
    // The new pane takes focus and opens as a shell.
    assert_eq!(focused(&a), *new_id);
    let o = opens(&mut a);
    assert!(matches!(&o[..], [Plan::Start { pane, params }] if pane == new_id && params.line.is_none()));

    pk(&mut a, 's');
    let ops = commit(&mut a);
    assert!(matches!(&ops[..], [WsOp::SplitPane { dir: Dir::Vertical, .. }]));

    pk(&mut a, 't');
    let ops = commit(&mut a);
    let [WsOp::AddTab { workspace, name, .. }] = &ops[..] else { panic!("{ops:?}") };
    assert_eq!((workspace.as_str(), name.as_str()), ("w1", "shell 2"), "\"shell\" is taken");
    assert_eq!(a.active().unwrap().1.name, "shell 2");
}

#[test]
fn asking_for_a_command_saves_it_on_the_pane() {
    let mut a = open_w1();
    pk(&mut a, 'T');
    let Some(Dialog::Form(f)) = &a.dialog else { panic!() };
    assert!(f.title.contains("command"));
    for c in "nvim .".chars() {
        a.on_key(key(c));
    }
    a.on_key(code(KeyCode::Enter));
    assert!(a.dialog.is_none());
    let ops = commit(&mut a);
    let [WsOp::AddTab { name, pane_id, .. }, WsOp::SetCommand { pane, command }] = &ops[..] else { panic!("{ops:?}") };
    assert_eq!(name, "nvim");
    assert_eq!((pane, command.as_deref()), (pane_id, Some("nvim .")));
    // The pane starts through the shell line.
    let o = opens(&mut a);
    assert!(matches!(&o[..], [Plan::Start { params, .. }] if params.line.as_deref() == Some("nvim .")));

    // Empty means a shell: no SetCommand.
    pk(&mut a, 'T');
    a.on_key(code(KeyCode::Enter));
    let ops = commit(&mut a);
    assert!(matches!(&ops[..], [WsOp::AddTab { .. }]), "{ops:?}");

    // V / S ask too, and Esc cancels.
    attach_pending(&mut a);
    pk(&mut a, 'V');
    for c in "claude".chars() {
        a.on_key(key(c));
    }
    a.on_key(code(KeyCode::Enter));
    let ops = commit(&mut a);
    let [WsOp::SplitPane { dir, new_id, .. }, WsOp::SetCommand { pane, command }] = &ops[..] else { panic!("{ops:?}") };
    assert_eq!((*dir, pane, command.as_deref()), (Dir::Horizontal, new_id, Some("claude")));
    pk(&mut a, 'S');
    a.on_key(code(KeyCode::Esc));
    assert!(a.dialog.is_none() && a.actions.iter().all(|x| !matches!(x, Action::Update(_))));
    pk(&mut a, 'S');
    a.on_key(key('x'));
    a.on_key(code(KeyCode::Enter));
    let ops = commit(&mut a);
    assert!(matches!(&ops[..], [WsOp::SplitPane { dir: Dir::Vertical, .. }, WsOp::SetCommand { .. }]));
}

#[test]
fn tab_names_are_made_unique() {
    let mut a = open_w1();
    for _ in 0..2 {
        pk(&mut a, 'T');
        for c in "sh -c 'x'".chars() {
            a.on_key(key(c));
        }
        a.on_key(code(KeyCode::Enter));
        commit(&mut a);
    }
    let names: Vec<_> = a.active().map(|(w, _)| w.tabs.iter().map(|t| t.name.clone()).collect()).unwrap();
    assert_eq!(names, ["shell", "sh", "sh 2"]);
}

#[test]
fn resize_keys_send_resize_ops() {
    let mut a = three_panes();
    let tab = a.active().unwrap().1.id.clone();
    let pane = focused(&a);
    for (k, dir, sign) in [('L', Dir::Horizontal, 1), ('H', Dir::Horizontal, -1), ('J', Dir::Vertical, 1), ('K', Dir::Vertical, -1)] {
        pk(&mut a, k);
        let ops = commit(&mut a);
        let [WsOp::ResizePane { tab: t, pane: p, dir: d, delta }] = &ops[..] else { panic!("{ops:?}") };
        assert_eq!((t, p, *d), (&tab, &pane, dir));
        assert_eq!(delta.signum(), sign);
    }
}

#[test]
fn a_program_in_mode_2048_gets_its_size_in_band() {
    let mut a = three_panes();
    let id = a.slots.keys().min().unwrap().clone();
    a.actions.clear();
    // Turning the mode on (or seeing it in an attach's replay) reports the size once.
    a.on_stream(&id, hc_client::StreamMsg::Data(b"\x1b[?2048h".to_vec()));
    a.on_stream(&id, hc_client::StreamMsg::Data(b"\x1b[?2048h".to_vec()));
    let (cols, rows) = a.slots[&id].size;
    let reports: Vec<_> = a.actions.iter().filter(|x| matches!(x, Action::SizeReport { .. })).collect();
    assert!(matches!(&reports[..], [Action::SizeReport { pane, cols: c, rows: r }] if *pane == id && (*c, *r) == (cols, rows)), "{reports:?}");
    a.actions.clear();
    // A resize: the stream first, then the report with the new size; panes without the mode get none.
    a.set_screen(rect(0, 0, 80, 20));
    let (cols, rows) = a.slots[&id].size;
    let i = a.actions.iter().position(|x| matches!(x, Action::Resize { pane, .. } if *pane == id)).unwrap();
    assert!(matches!(a.actions.get(i + 1), Some(Action::SizeReport { pane, cols: c, rows: r }) if *pane == id && (*c, *r) == (cols, rows)), "{:?}", a.actions);
    assert_eq!(a.actions.iter().filter(|x| matches!(x, Action::SizeReport { .. })).count(), 1);
}

#[test]
fn a_resize_reaches_the_streams_and_the_parsers() {
    let mut a = three_panes();
    a.actions.clear();
    pk(&mut a, 'H'); // narrower, so the layout changes
    let before: HashMap<String, (u16, u16)> = a.slots.iter().map(|(k, s)| (k.clone(), s.size)).collect();
    commit(&mut a);
    let resized: Vec<_> = a.actions.iter().filter(|x| matches!(x, Action::Resize { .. })).collect();
    assert!(!resized.is_empty(), "{:?}", a.actions);
    for (id, slot) in &a.slots {
        let parser = slot.view.as_ref().unwrap().parser.screen().size();
        assert_eq!((parser.1.get(), parser.0.get()), slot.size, "{id}: parser follows the stream");
    }
    assert_ne!(before, a.slots.iter().map(|(k, s)| (k.clone(), s.size)).collect::<HashMap<_, _>>());
    a.actions.clear();

    // The terminal got smaller: every pane is told once.
    a.set_screen(rect(0, 0, 80, 20));
    let n = a.actions.iter().filter(|x| matches!(x, Action::Resize { .. })).count();
    assert_eq!(n, 3);
    a.actions.clear();
    a.set_screen(rect(0, 0, 80, 20));
    assert!(a.actions.is_empty(), "same size: nothing to do");
    // Sizes are always the inner cells of the rects.
    for (id, r) in a.pane_rects() {
        assert_eq!(a.slots[&id].size, (r.width - 2, r.height - 2));
    }
}

#[test]
fn tab_keys_switch_and_wrap() {
    let mut a = open_w1();
    pk(&mut a, 't');
    commit(&mut a);
    pk(&mut a, 't');
    commit(&mut a);
    assert_eq!(a.active().unwrap().0.active_tab, 2);
    attach_pending(&mut a);
    pk(&mut a, '1');
    assert!(matches!(&a.actions[0], Action::Update(ops) if ops == &[WsOp::SetActiveTab { workspace: "w1".into(), index: 0 }]));
    assert_eq!(a.active().unwrap().0.active_tab, 0, "switches at once");
    pk(&mut a, '[');
    assert_eq!(a.active().unwrap().0.active_tab, 2, "wraps back");
    pk(&mut a, ']');
    assert_eq!(a.active().unwrap().0.active_tab, 0, "and forward");
    pk(&mut a, '2');
    assert_eq!(a.active().unwrap().0.active_tab, 1);
    a.actions.clear();
    pk(&mut a, '9');
    assert!(a.actions.is_empty());
    assert!(a.current_flash().is_some_and(|(m, e)| e && m.contains("no tab 9")));
    assert_eq!(a.active().unwrap().0.active_tab, 1);
}

#[test]
fn switching_tabs_keeps_the_streams_of_running_panes() {
    let mut a = three_panes();
    let first: Vec<String> = a.active().unwrap().1.layout.panes().iter().map(|p| p.id.clone()).collect();
    // The loop records started terminals in the doc; do the same here.
    let mut doc = a.doc.clone();
    for p in &first {
        apply(&mut doc, &WsOp::SetTerminal { pane: p.clone(), terminal: Some(format!("t-{p}")) }).unwrap();
        a.set.terminals.insert(format!("t-{p}"), terminal(&format!("t-{p}"), true));
    }
    a.on_doc(doc);
    // The splits resized the panes; that resync is not the point here.
    a.resync_due(Instant::now() + Duration::from_secs(1));
    a.actions.clear();
    let sizes: Vec<(u16, u16)> = first.iter().map(|p| a.slots[p].size).collect();
    pk(&mut a, 't');
    commit(&mut a);
    // A detached terminal goes back to the core's own size, and its
    // program then prints for that size: the hidden panes stay attached.
    assert!(!a.actions.iter().any(|x| matches!(x, Action::Detach(_) | Action::Resize { .. })), "{:?}", a.actions);
    let o = opens(&mut a);
    assert!(matches!(&o[..], [Plan::Start { .. }]), "the new tab starts a shell");
    attach_pending(&mut a);
    // Their output still reaches their screens, and asks for no redraw.
    assert!(!a.on_stream(&first[0], hc_client::StreamMsg::Data(b"while hidden".to_vec())));
    assert!(a.next_resync().is_none());

    // Back to tab 1: nothing to open, the same streams and sizes; each
    // pane takes a fresh picture from the core once.
    pk(&mut a, '1');
    assert!(opens(&mut a).is_empty());
    assert_eq!(first.iter().map(|p| a.slots[p].size).collect::<Vec<_>>(), sizes);
    assert!(a.slots[&first[0]].view.as_ref().unwrap().parser.screen().contents().contains("while hidden"));
    a.actions.clear();
    a.resync_due(a.next_resync().expect("a fresh picture is planned") + Duration::from_secs(1));
    let mut again: Vec<String> = opens(&mut a).iter().map(|p| p.pane().to_string()).collect();
    again.sort();
    let mut want = first.clone();
    want.sort();
    assert_eq!(again, want);
}

#[test]
fn a_hidden_pane_that_ends_or_leaves_the_document_lets_go_of_its_stream() {
    let mut a = three_panes();
    let first: Vec<String> = a.active().unwrap().1.layout.panes().iter().map(|p| p.id.clone()).collect();
    let mut doc = a.doc.clone();
    for p in &first {
        apply(&mut doc, &WsOp::SetTerminal { pane: p.clone(), terminal: Some(format!("t-{p}")) }).unwrap();
        a.set.terminals.insert(format!("t-{p}"), terminal(&format!("t-{p}"), true));
    }
    a.on_doc(doc);
    pk(&mut a, 't');
    commit(&mut a);
    attach_pending(&mut a);

    // Its program ends while nobody looks: it starts over when shown.
    assert!(!a.on_stream(&first[0], hc_client::StreamMsg::Closed(None)));
    assert!(!a.slots.contains_key(&first[0]));
    assert!(matches!(&a.actions[..], [Action::Detach(p)] if *p == first[0]));

    // Its pane is closed from elsewhere (the CLI): the stream goes too.
    a.actions.clear();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::ClosePane { pane: first[1].clone() }).unwrap();
    a.on_doc(doc);
    assert!(!a.slots.contains_key(&first[1]) && a.slots.contains_key(&first[2]));
    assert!(a.actions.iter().any(|x| matches!(x, Action::Detach(p) if *p == first[1])));

    // Back on the first tab the ended one opens again.
    a.actions.clear();
    pk(&mut a, '1');
    assert!(opens(&mut a).iter().any(|p| p.pane() == first[0]));
}

#[test]
fn a_tab_with_missing_terminals_attaches_the_live_and_starts_the_rest() {
    let mut a = three_panes();
    let panes: Vec<String> = a.active().unwrap().1.layout.panes().iter().map(|p| p.id.clone()).collect();
    let mut doc = a.doc.clone();
    for (i, p) in panes.iter().enumerate() {
        apply(&mut doc, &WsOp::SetTerminal { pane: p.clone(), terminal: Some(format!("t{i}")) }).unwrap();
    }
    apply(&mut doc, &WsOp::SetCommand { pane: panes[2].clone(), command: Some("nvim .".into()) }).unwrap();
    a.set.terminals.insert("t0".into(), terminal("t0", true));
    a.set.terminals.insert("t1".into(), terminal("t1", false));
    // t2 is not known at all.
    a.on_doc(doc);
    // A fresh look at the tab, as when Hiero starts.
    a.slots.clear();
    a.actions.clear();
    a.sync();
    let o = opens(&mut a);
    // The ended pane needs no stream: it shows why it ended.
    assert_eq!(o.len(), 2);
    assert!(matches!(&o[0], Plan::Attach { addr, .. } if addr == "t0"));
    assert!(matches!(&o[1], Plan::Start { params, .. } if params.line.as_deref() == Some("nvim .")), "lost: its command");
    let ended = a.slots[&panes[1]].view.as_ref().unwrap();
    assert!(ended.ended.is_some() && ended.addr == "t1", "finished on its own: stays ended");
}

// ---- W4 -------------------------------------------------------------------

#[test]
fn restart_rule() {
    assert_eq!(fate(None), Fate::Missing);
    assert_eq!(fate(Some(&terminal("t", true))), Fate::Running);
    for r in ["server_stop", "host_shutdown", "holder_lost", "stopped_by_restart"] {
        assert_eq!(fate(Some(&finished("t", r, None))), Fate::Missing, "{r}");
    }
    assert_eq!(fate(Some(&finished("t", "exited", Some(2)))), Fate::Ended("exited (code 2)".into()));
    assert_eq!(fate(Some(&finished("t", "killed", None))), Fate::Ended("killed".into()));
    // No reason at all: leave it alone rather than guess.
    assert!(matches!(fate(Some(&terminal("t", false))), Fate::Ended(_)));
}

/// Workspace w1 with two tabs: tab 1 (open) has 1 pane, tab 2 has 2.
/// Every pane records a terminal `t-<pane>`; the set is empty.
fn two_tabs() -> (WsApp, Vec<String>) {
    let mut a = app();
    a.open_workspace("w1");
    attach_pending(&mut a);
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::AddTab { workspace: "w1".into(), id: "t2".into(), name: "two".into(), pane_id: "x1".into() }).unwrap();
    apply(&mut doc, &WsOp::SplitPane { pane: "x1".into(), dir: Dir::Horizontal, new_id: "x2".into() }).unwrap();
    apply(&mut doc, &WsOp::SetCommand { pane: "x2".into(), command: Some("nvim .".into()) }).unwrap();
    apply(&mut doc, &WsOp::SetActiveTab { workspace: "w1".into(), index: 0 }).unwrap();
    let panes = ["n-w1", "x1", "x2"].map(String::from).to_vec();
    for p in &panes {
        apply(&mut doc, &WsOp::SetTerminal { pane: p.clone(), terminal: Some(format!("t-{p}")) }).unwrap();
    }
    a.on_doc(doc);
    // Forget what loading the doc already asked for: tests start from a clean slate.
    a.actions.clear();
    a.starting.clear();
    a.recent.clear();
    a.slots.clear();
    (a, panes)
}

fn starts(a: &mut WsApp) -> Vec<(String, Option<String>)> {
    std::mem::take(&mut a.actions)
        .into_iter()
        .filter_map(|x| match x {
            Action::Start { pane, params } => Some((pane, params.line)),
            _ => None,
        })
        .collect()
}

#[test]
fn restore_starts_hidden_panes_without_attaching_and_never_twice() {
    let (mut a, _) = two_tabs();
    a.actions.clear();
    // Nothing is known: the visible pane gets a stream, the hidden two are started in the background.
    a.slots.clear();
    a.sync();
    let acts = std::mem::take(&mut a.actions);
    let mut started: Vec<_> = acts
        .iter()
        .filter_map(|x| match x {
            Action::Start { pane, params } => Some((pane.clone(), params.line.clone())),
            _ => None,
        })
        .collect();
    started.sort();
    assert_eq!(started, [("x1".to_string(), None), ("x2".to_string(), Some("nvim .".to_string()))]);
    let opened: Vec<_> = acts.iter().filter(|x| matches!(x, Action::Open { .. })).collect();
    assert_eq!(opened.len(), 1, "only the visible tab gets attach streams");
    assert!(a.slots.keys().all(|p| p == "n-w1"));

    // Syncing again while they start does nothing.
    a.sync();
    a.sync();
    assert!(starts(&mut a).is_empty());

    // One finished; the terminal list does not show it yet: still nothing.
    a.on_started("x1", Ok("t-x1".into()));
    assert!(starts(&mut a).is_empty());
    // The other one failed: not retried in a loop.
    a.on_started("x2", Err("boom".into()));
    a.sync();
    assert!(starts(&mut a).is_empty());
    assert!(a.current_flash().is_some_and(|(m, e)| e && m.contains("boom")));
}

#[test]
fn restore_waits_for_the_first_snapshot_and_skips_running_and_ended() {
    let (mut a, _) = two_tabs();
    a.actions.clear();
    a.synced = false;
    a.sync();
    assert!(a.actions.is_empty(), "before the snapshot every terminal looks missing");
    a.set.terminals.insert("t-x1".into(), terminal("t-x1", true));
    a.set.terminals.insert("t-x2".into(), finished("t-x2", "killed", None));
    a.set.terminals.insert("t-n-w1".into(), terminal("t-n-w1", true));
    a.synced = true;
    a.sync();
    assert!(starts(&mut a).is_empty(), "one runs, one was killed on purpose");
    // After a reboot the killed-by-system one comes back.
    a.set.terminals.insert("t-x2".into(), finished("t-x2", "host_shutdown", None));
    a.sync();
    assert_eq!(starts(&mut a), [("x2".to_string(), Some("nvim .".to_string()))]);
}

#[test]
fn restore_off_starts_nothing_until_enter() {
    let (mut a, _) = two_tabs();
    a.auto_restore = false;
    a.actions.clear();
    a.slots.clear();
    a.sync();
    assert!(a.actions.is_empty(), "{:?}", a.actions);
    let slot = &a.slots["n-w1"];
    assert!(slot.idle && slot.view.is_none());
    a.focus = Focus::Workspace;
    assert_eq!(a.on_key(code(KeyCode::Enter)), None);
    let o = opens(&mut a);
    assert!(matches!(&o[..], [Plan::Start { pane, .. }] if pane == "n-w1"));
    // Switching to the hidden tab leaves its panes idle too.
    pk(&mut a, '2');
    assert!(a.slots.values().all(|s| s.idle));
}

#[test]
fn delete_asks_about_the_terminals() {
    let (mut a, panes) = two_tabs();
    for p in &panes {
        a.set.terminals.insert(format!("t-{p}"), terminal(&format!("t-{p}"), true));
    }
    a.slots.clear();
    a.sync();
    a.actions.clear();
    a.focus = Focus::Sidebar;
    a.sel = "w1".into();
    // y: delete, then end the terminals only once the write succeeds.
    a.on_key(key('D'));
    a.on_key(key('y'));
    let acts = std::mem::take(&mut a.actions);
    let [Action::UpdateThenKill { ops, kill }] = &acts[..] else { panic!("{acts:?}") };
    let mut addrs = kill.clone();
    addrs.sort();
    assert_eq!(addrs, ["t-n-w1", "t-x1", "t-x2"]);
    assert_eq!(ops, &[WsOp::DeleteWorkspace { id: "w1".into() }]);
    // k: only delete.
    a.on_key(key('D'));
    a.on_key(key('k'));
    assert_eq!(only_update(&mut a), [WsOp::DeleteWorkspace { id: "w1".into() }]);
    // n and Esc: nothing.
    for c in [key('n'), code(KeyCode::Esc)] {
        a.on_key(key('D'));
        a.on_key(c);
        assert!(a.dialog.is_none() && a.actions.is_empty());
    }
    // A project kills the terminals of all its workspaces after deleting.
    a.sel = "p1".into();
    a.on_key(key('D'));
    a.on_key(key('y'));
    let acts = std::mem::take(&mut a.actions);
    assert!(matches!(&acts[..], [Action::UpdateThenKill { ops, kill }]
        if kill.len() == 3 && ops == &[WsOp::DeleteProject { id: "p1".into() }]));
    // `k` means nothing in other questions.
    a.focus = Focus::Workspace;
    a.on_key(ctrl_space());
    a.on_key(key('x'));
    assert!(matches!(a.dialog, Some(Dialog::Confirm { .. })) || a.dialog.is_none());
}

#[test]
fn help_scrolls_and_any_other_key_closes() {
    let mut a = app();
    a.set_screen(Rect::new(0, 0, 80, 24));
    a.dialog = Some(Dialog::Help(0));
    a.on_key(key('j'));
    assert!(matches!(a.dialog, Some(Dialog::Help(1))));
    a.on_key(key('G'));
    let Some(Dialog::Help(end)) = a.dialog else { panic!() };
    assert_eq!(end, ws_ui::help_lines("").len() - 20, "the last line is visible on 24 rows");
    a.on_key(key('x'));
    assert!(a.dialog.is_none());
}

#[test]
fn zoom_fills_the_area_and_toggles() {
    let mut a = three_panes();
    a.actions.clear();
    let f = focused(&a);
    assert_eq!(a.pane_rects().len(), 3);
    pk(&mut a, 'z');
    assert!(a.zoomed());
    let r = a.pane_rects();
    assert_eq!(r, [(f.clone(), a.panes_area)]);
    // Only the zoomed pane is resized; the others keep their streams.
    assert!(matches!(&a.actions[..], [Action::Resize { pane, .. }] if *pane == f), "{:?}", a.actions);
    assert!(a.slots.len() == 3);
    a.actions.clear();
    pk(&mut a, 'z');
    assert!(!a.zoomed());
    assert_eq!(a.pane_rects().len(), 3);
    assert!(matches!(&a.actions[..], [Action::Resize { pane, .. }] if *pane == f));
    assert!(!a.actions.iter().any(|x| matches!(x, Action::Update(_))), "zoom is not saved");

    // Moving the focus or switching tabs ends the zoom.
    pk(&mut a, 'z');
    pk(&mut a, 'h');
    assert!(!a.zoomed());
    pk(&mut a, 'z');
    pk(&mut a, 't');
    commit(&mut a);
    assert!(!a.zoomed());
}

#[test]
fn closing_a_pane_asks_then_kills_and_closes() {
    let mut a = three_panes();
    let f = focused(&a);
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: f.clone(), terminal: Some("t77".into()) }).unwrap();
    a.on_doc(doc);
    a.actions.clear();
    pk(&mut a, 'x');
    let Some(Dialog::Confirm { message, .. }) = &a.dialog else { panic!() };
    assert!(message.contains("will end"), "{message}");
    assert!(a.actions.is_empty());
    a.on_key(key('q'));
    assert!(a.dialog.is_some(), "other keys don't answer, and q does not quit");
    a.on_key(key('n'));
    assert!(a.dialog.is_none() && a.actions.is_empty());

    pk(&mut a, 'x');
    a.on_key(key('y'));
    assert!(matches!(&a.actions[..], [Action::UpdateThenKill { ops, kill }]
        if kill == &["t77".to_string()] && ops == &[WsOp::ClosePane { pane: f.clone() }]), "{:?}", a.actions);
    commit(&mut a);
    // The pane is gone and its stream closes; the focus moved on.
    assert!(a.actions.iter().any(|x| matches!(x, Action::Detach(p) if *p == f)));
    assert_ne!(focused(&a), f);
    assert!(!a.slots.contains_key(&f));
}

#[test]
fn closing_the_last_pane_of_the_last_tab_shows_the_error() {
    let mut a = open_w1();
    pk(&mut a, 'x');
    assert!(a.dialog.is_none(), "no point asking");
    assert!(a.current_flash().is_some_and(|(m, e)| e && m.contains("delete the workspace")));
    pk(&mut a, 'X');
    assert!(a.dialog.is_none());
    assert!(a.actions.is_empty());
}

#[test]
fn closing_the_last_pane_of_a_tab_closes_the_tab() {
    let mut a = open_w1();
    pk(&mut a, 't');
    commit(&mut a);
    attach_pending(&mut a);
    let only = focused(&a);
    pk(&mut a, 'x');
    a.on_key(key('y'));
    // Nothing was started yet, so there is nothing to kill.
    assert!(matches!(&a.actions[..], [Action::Update(ops)] if ops == &[WsOp::ClosePane { pane: only.clone() }]));
    commit(&mut a);
    assert_eq!(a.active().unwrap().0.tabs.len(), 1);
}

#[test]
fn closing_a_tab_kills_all_its_terminals() {
    let mut a = three_panes();
    let (tab, panes) = {
        let (_, t) = a.active().unwrap();
        (t.id.clone(), t.layout.panes().iter().map(|p| p.id.clone()).collect::<Vec<_>>())
    };
    let mut doc = a.doc.clone();
    for (i, p) in panes.iter().enumerate().take(2) {
        apply(&mut doc, &WsOp::SetTerminal { pane: p.clone(), terminal: Some(format!("t{i}")) }).unwrap();
    }
    a.on_doc(doc);
    pk(&mut a, 't');
    commit(&mut a);
    // Back on tab 1.
    pk(&mut a, '1');
    a.actions.clear();
    pk(&mut a, 'X');
    let Some(Dialog::Confirm { message, .. }) = &a.dialog else { panic!() };
    assert!(message.contains("3 pane"), "{message}");
    a.on_key(key('y'));
    let [Action::UpdateThenKill { ops, kill }] = &a.actions[..] else { panic!("{:?}", a.actions) };
    assert_eq!(kill, &["t0".to_string(), "t1".to_string()]);
    assert_eq!(ops, &[WsOp::CloseTab { id: tab }]);
}

#[test]
fn rename_pane_form() {
    let mut a = open_w1();
    let pane = a.focused_pane().unwrap();
    pk(&mut a, 'R');
    let Some(Dialog::Form(f)) = &a.dialog else { panic!() };
    assert_eq!(f.fields[0].input.value(), "", "no name yet");
    for c in "api server".chars() {
        a.on_key(key(c));
    }
    a.on_key(code(KeyCode::Enter));
    let ops = commit(&mut a);
    assert!(matches!(&ops[..], [WsOp::RenamePane { pane: p, name: Some(n) }] if *p == pane && n == "api server"));
    assert_eq!(a.doc.pane(&pane).unwrap().2.name.as_deref(), Some("api server"));

    // Opening it again shows the name; clearing it sends None.
    pk(&mut a, 'R');
    let Some(Dialog::Form(f)) = &a.dialog else { panic!() };
    assert_eq!(f.fields[0].input.value(), "api server");
    for _ in 0.."api server".len() {
        a.on_key(code(KeyCode::Backspace));
    }
    a.on_key(code(KeyCode::Enter));
    let ops = commit(&mut a);
    assert!(matches!(&ops[..], [WsOp::RenamePane { name: None, .. }]));
}

#[test]
fn rename_tab_form() {
    let mut a = open_w1();
    pk(&mut a, 'r');
    let Some(Dialog::Form(f)) = &a.dialog else { panic!() };
    assert_eq!(f.fields[0].input.value(), "shell");
    for _ in 0..5 {
        a.on_key(code(KeyCode::Backspace));
    }
    for c in "editor".chars() {
        a.on_key(key(c));
    }
    a.on_key(code(KeyCode::Enter));
    let ops = commit(&mut a);
    assert!(matches!(&ops[..], [WsOp::RenameTab { name, .. }] if name == "editor"));
    assert_eq!(a.active().unwrap().1.name, "editor");
}

#[test]
fn pane_keys_need_an_open_workspace() {
    let mut a = app();
    for c in ['t', 'T', 'v', 's', 'V', 'S', 'r', 'x', 'X'] {
        pk(&mut a, c);
        assert!(a.dialog.is_none() && a.actions.is_empty(), "{c}");
        assert!(a.current_flash().is_some_and(|(m, _)| m.contains("open a workspace")), "{c}");
    }
    // Moving, resizing and zooming quietly do nothing.
    for c in ['h', 'j', 'k', 'l', 'H', 'J', 'K', 'L', 'z', '1', '[', ']'] {
        pk(&mut a, c);
    }
    assert!(a.actions.is_empty());
}

#[test]
fn keys_and_paste_go_only_to_the_focused_pane() {
    let mut a = three_panes();
    let f = focused(&a);
    assert_eq!(a.on_key(key('a')), Some(Out::Key(key('a'))));
    assert_eq!(a.on_paste("hi").as_deref(), Some("hi"));
    // The loop sends to `focused_pane`, and that follows the doc.
    pk(&mut a, 'h');
    assert_ne!(focused(&a), f);
    // Only the focused slot shows a cursor: the UI asks `focused_pane`.
    assert_eq!(a.focused_pane().unwrap(), "n-w1");
}

// ---- core restart while Hiero is open ------------------------------------------

fn snapshot(terms: Vec<Terminal>) -> WatchMsg {
    WatchMsg::Snapshot { seq: 9, terminals: terms }
}

fn closed(why: &str) -> hc_client::StreamMsg {
    hc_client::StreamMsg::Closed(Some(serde_json::json!({ "reason": why })))
}

/// two_tabs with every terminal running, the visible pane attached, and
/// the first snapshot seen.
fn running_two_tabs() -> (WsApp, Vec<String>) {
    let (mut a, panes) = two_tabs();
    for p in &panes {
        a.set.terminals.insert(format!("t-{p}"), terminal(&format!("t-{p}"), true));
    }
    a.connected_once = true;
    a.client_up = true;
    a.sync();
    attach_pending(&mut a);
    assert!(a.slots["n-w1"].view.is_some());
    (a, panes)
}

#[test]
fn a_core_restart_brings_the_panes_back_by_itself() {
    let (mut a, _) = running_two_tabs();
    // The core stops: the stream closes, then the watcher reports it.
    a.on_stream("n-w1", closed("server_stop"));
    assert!(a.slots["n-w1"].lost && a.slots["n-w1"].view.as_ref().unwrap().ended.is_some());
    assert!(a.actions.is_empty(), "the list still says it runs: wait for the new one");
    a.on_watch(&WatchMsg::Disconnected { error: "gone".into() });
    assert!(a.disconnected.is_some() && !a.client_up);

    // The core is back and everything it had is finished by the restart;
    // the hidden x2 had been ended by the person before.
    let snap = snapshot(vec![
        finished("t-n-w1", "stopped_by_restart", None),
        finished("t-x1", "server_stop", None),
        finished("t-x2", "exited", Some(0)),
    ]);
    a.on_watch(&snap);
    assert!(a.disconnected.is_none());
    assert!(a.actions.is_empty(), "nothing starts before requests work again");
    a.sync();
    assert!(a.actions.is_empty());

    a.on_connected();
    let acts = std::mem::take(&mut a.actions);
    let mut started: Vec<String> = acts
        .iter()
        .filter_map(|x| match x {
            Action::Start { pane, .. } => Some(pane.clone()),
            Action::Open { plan: Plan::Start { pane, .. }, .. } => Some(pane.clone()),
            _ => None,
        })
        .collect();
    started.sort();
    assert_eq!(started, ["n-w1", "x1"], "x2 was ended on purpose");
    assert!(a.current_flash().is_some_and(|(m, e)| !e && m == "core restarted — restored 2 panes"), "{:?}", a.current_flash());
    assert!(a.slots["n-w1"].view.is_none() && !a.slots["n-w1"].lost, "a fresh slot, opening");

    // Asking again does nothing more.
    a.on_connected();
    a.sync();
    assert!(a.actions.is_empty());
}

#[test]
fn a_pane_the_program_ended_stays_ended_after_a_reconnect() {
    let (mut a, _) = running_two_tabs();
    a.on_stream("n-w1", closed("exited"));
    a.on_watch(&WatchMsg::Disconnected { error: "gone".into() });
    a.on_watch(&snapshot(vec![
        finished("t-n-w1", "exited", Some(0)),
        terminal("t-x1", true),
        terminal("t-x2", true),
    ]));
    a.on_connected();
    assert!(a.actions.is_empty(), "{:?}", a.actions);
    assert!(a.current_flash().is_none());
    assert!(a.slots["n-w1"].view.as_ref().unwrap().ended.is_some());
    // Killed on purpose is the same.
    a.on_watch(&snapshot(vec![finished("t-n-w1", "killed", None), terminal("t-x1", true), terminal("t-x2", true)]));
    assert!(a.actions.is_empty());
}

#[test]
fn a_lost_stream_to_a_running_terminal_attaches_again() {
    let (mut a, _) = running_two_tabs();
    a.on_stream("n-w1", closed("server_stop"));
    a.on_watch(&WatchMsg::Disconnected { error: "gone".into() });
    // The holder kept the terminals alive across the restart.
    a.on_watch(&snapshot(["t-n-w1", "t-x1", "t-x2"].map(|t| terminal(t, true)).to_vec()));
    a.on_connected();
    let o = opens(&mut a);
    assert!(matches!(&o[..], [Plan::Attach { pane, addr }] if pane == "n-w1" && addr == "t-n-w1"), "{o:?}");
    assert!(a.current_flash().is_none(), "nothing was restarted");
}

#[test]
fn a_pane_that_failed_to_open_while_the_core_was_away_is_tried_again() {
    let (mut a, _) = running_two_tabs();
    a.slots.get_mut("n-w1").unwrap().error = Some("not connected to herdr-core".into());
    a.on_watch(&WatchMsg::Disconnected { error: "gone".into() });
    a.on_watch(&snapshot(["t-n-w1", "t-x1", "t-x2"].map(|t| terminal(t, true)).to_vec()));
    a.on_connected();
    assert!(matches!(&opens(&mut a)[..], [Plan::Attach { pane, .. }] if pane == "n-w1"));
}

#[test]
fn restore_off_leaves_a_lost_pane_idle_after_a_restart() {
    let (mut a, _) = running_two_tabs();
    a.auto_restore = false;
    a.on_stream("n-w1", closed("server_stop"));
    a.on_watch(&WatchMsg::Disconnected { error: "gone".into() });
    a.on_watch(&snapshot(vec![]));
    a.on_connected();
    assert!(!a.actions.iter().any(|x| matches!(x, Action::Start { .. } | Action::Open { .. })), "{:?}", a.actions);
    assert!(a.slots["n-w1"].idle);
}

#[test]
fn a_stream_closed_by_the_system_restarts_once_the_list_says_so() {
    let (mut a, _) = running_two_tabs();
    // The terminal's own host went down while the core stayed up.
    a.set.terminals.insert("t-n-w1".into(), finished("t-n-w1", "host_shutdown", None));
    a.on_stream("n-w1", closed("host_shutdown"));
    assert!(a.actions.is_empty(), "not at once: the core may be stopping");
    a.on_tick();
    let o = opens(&mut a);
    assert!(matches!(&o[..], [Plan::Start { pane, .. }] if pane == "n-w1"), "{o:?}");
    // One that exited is left alone.
    let (mut b, _) = running_two_tabs();
    b.set.terminals.insert("t-n-w1".into(), finished("t-n-w1", "exited", Some(0)));
    b.on_stream("n-w1", closed("exited"));
    b.on_tick();
    assert!(b.actions.is_empty());
    // Not while the core is away.
    let (mut c, _) = running_two_tabs();
    c.set.terminals.insert("t-n-w1".into(), finished("t-n-w1", "server_stop", None));
    c.on_stream("n-w1", closed("server_stop"));
    c.on_watch(&WatchMsg::Disconnected { error: "gone".into() });
    c.on_tick();
    assert!(c.actions.is_empty());
}

// ---- sidebar: hide and resize ---------------------------------------------------

#[test]
fn the_sidebar_hides_and_the_panes_take_the_width() {
    let mut a = app();
    a.set_screen(rect(0, 0, 120, 40));
    open_attached(&mut a, "w1");
    a.focus = Focus::Sidebar;
    let shown = a.panes_area;
    assert_eq!(shown.width, 120 - 26);
    let size = a.slots["n-w1"].size;

    pk(&mut a, 'b');
    assert!(a.sidebar_hidden && a.sidebar_cols() == 0);
    assert_eq!(a.panes_area.width, 120);
    assert_eq!(a.focus, Focus::Workspace, "a hidden sidebar can't have the keys");
    let new = a.slots["n-w1"].size;
    assert_eq!(new.0, size.0 + 26);
    assert!(a.actions.iter().any(|x| matches!(x, Action::Resize { pane, cols, .. } if pane == "n-w1" && *cols == new.0)));
    assert_eq!(a.slots["n-w1"].view.as_ref().unwrap().parser.screen().size().1.get(), new.0, "the parser follows");

    // w asks for the sidebar: it comes back with the keyboard.
    a.actions.clear();
    pk(&mut a, 'w');
    assert!(!a.sidebar_hidden && a.focus == Focus::Sidebar);
    assert_eq!(a.slots["n-w1"].size, size);
    pk(&mut a, 'b');
    pk(&mut a, 'b');
    assert!(!a.sidebar_hidden);
}

/// The lines of history above a pane's screen, oldest first.
fn history(a: &mut WsApp, pane: &str) -> Vec<String> {
    let screen = a.slots.get_mut(pane).unwrap().view.as_mut().unwrap().parser.screen_mut();
    let n = screen.scrollback_len();
    let mut out = Vec::new();
    // Page up from the oldest line, a screen at a time.
    let rows = screen.size().0.get() as usize;
    let mut top = n;
    while top > 0 {
        screen.set_scrollback(top);
        let take = rows.min(top);
        out.extend(screen.contents().lines().take(take).map(|l| l.trim_end().to_string()));
        top -= take;
    }
    screen.set_scrollback(0);
    out
}

#[test]
fn panes_keep_history_and_get_it_back_from_a_fresh_attach() {
    let mut a = app();
    a.scrollback = 50;
    open_attached(&mut a, "w1");
    a.focus = Focus::Sidebar;
    let rows = a.slots["n-w1"].size.1 as usize;
    let lines: String = (1..=rows + 10).map(|i| format!("line{i}\r\n")).collect();
    feed(&mut a, "n-w1", &lines);
    let h = history(&mut a, "n-w1");
    assert_eq!(h.first().map(String::as_str), Some("line1"));
    assert_eq!(h.len(), 11, "the lines that scrolled off: {h:?}");

    // A full-screen program draws on the alternate screen: no history from it.
    feed(&mut a, "n-w1", "\x1b[?1049h");
    feed(&mut a, "n-w1", &"redraw\r\n".repeat(rows * 3));
    feed(&mut a, "n-w1", "\x1b[?1049l");
    assert_eq!(history(&mut a, "n-w1").len(), 11);

    // The cap holds.
    feed(&mut a, "n-w1", &"more\r\n".repeat(200));
    assert_eq!(history(&mut a, "n-w1").len(), 50);

    // A resync opens a new stream; the core paints history then the screen,
    // and the new parser keeps that history too.
    pk(&mut a, 'b');
    let at = a.next_resync().expect("a resync is planned");
    a.actions.clear();
    a.resync_due(at);
    let attempt = match a.actions.as_slice() {
        [Action::Open { attempt, .. }] => *attempt,
        other => panic!("{other:?}"),
    };
    let (cols, rows) = a.slots["n-w1"].size;
    assert!(a.on_opened("n-w1", attempt, Ok(("t-n-w1".into(), cols, rows))));
    let replay: String = (1..=rows as usize + 20).map(|i| format!("old{i}\r\n")).collect();
    feed(&mut a, "n-w1", &format!("\x1b[H\x1b[2J{replay}"));
    let h = history(&mut a, "n-w1");
    assert_eq!(h.first().map(String::as_str), Some("old1"));
    assert_eq!(h.len(), 21);
}

#[test]
fn a_resized_pane_takes_its_screen_again_and_keeps_showing_meanwhile() {
    let mut a = app();
    open_attached(&mut a, "w1");
    a.focus = Focus::Sidebar;
    let first = a.slots["n-w1"].attempt;
    a.on_stream("n-w1", hc_client::StreamMsg::Data(b"old picture".to_vec()));
    assert!(a.next_resync().is_none());

    pk(&mut a, 'b'); // hides the sidebar: the pane grows
    let size = a.slots["n-w1"].size;
    let at = a.next_resync().expect("a resync is planned");
    a.actions.clear();
    a.resync_due(at - Duration::from_millis(1));
    assert!(a.actions.is_empty(), "not before the size has held still");
    a.resync_due(at);
    let attempt = match a.actions.as_slice() {
        [Action::Open { plan: Plan::Attach { pane, .. }, attempt, cols, rows }] if pane == "n-w1" && (*cols, *rows) == size => *attempt,
        other => panic!("{other:?}"),
    };
    assert!(attempt != first && a.next_resync().is_none());
    // Until the new stream is open the old one keeps the pane.
    let text = |a: &WsApp| a.slots["n-w1"].view.as_ref().unwrap().parser.screen().contents();
    assert_eq!((a.slots["n-w1"].attempt, text(&a).trim()), (first, "old picture"));

    // The new stream is open: its screen takes over with its first output.
    assert!(a.on_opened("n-w1", attempt, Ok(("t-n-w1".into(), size.0, size.1))));
    assert_eq!((a.slots["n-w1"].attempt, text(&a).trim()), (attempt, "old picture"), "no empty pane in between");
    a.on_stream("n-w1", hc_client::StreamMsg::Data(b"real".to_vec()));
    assert_eq!(text(&a).trim(), "real");

    // A resync that fails, or whose pane ended meanwhile, changes nothing.
    pk(&mut a, 'w');
    a.resync_due(a.next_resync().unwrap());
    let Some(Action::Open { attempt: failed, .. }) = a.actions.last() else { panic!() };
    let failed = *failed;
    a.on_stream("n-w1", hc_client::StreamMsg::Data(b"kept".to_vec()));
    assert!(!a.on_opened("n-w1", failed, Err("no".into())));
    let slot = &a.slots["n-w1"];
    assert!(slot.error.is_none() && slot.attempt == attempt && text(&a).contains("kept"));
}

#[test]
fn the_sidebar_resizes_in_steps_inside_its_limits() {
    let mut a = app();
    a.set_screen(rect(0, 0, 200, 40));
    open_attached(&mut a, "w1");
    let start = a.slots["n-w1"].size.0;
    pk(&mut a, '>');
    assert_eq!(a.sidebar_w, 30);
    assert_eq!(a.slots["n-w1"].size.0, start - 4);
    pk(&mut a, '<');
    pk(&mut a, '<');
    assert_eq!(a.sidebar_w, 22);
    assert_eq!(a.slots["n-w1"].size.0, start + 4);
    for _ in 0..20 {
        pk(&mut a, '<');
    }
    assert_eq!(a.sidebar_w, ws_ui::SIDEBAR_MIN);
    for _ in 0..30 {
        pk(&mut a, '>');
    }
    assert_eq!(a.sidebar_w, ws_ui::SIDEBAR_MAX);
    // Resizing a hidden sidebar shows it.
    pk(&mut a, 'b');
    pk(&mut a, '<');
    assert!(!a.sidebar_hidden);
    // Narrow terminals give way: the workspace keeps at least half.
    a.set_screen(rect(0, 0, 50, 20));
    assert!(a.panes_area.width >= 25);
}

#[test]
fn the_sidebar_state_is_remembered() {
    let mut a = app();
    a.set_sidebar(Some(38), true);
    assert_eq!((a.sidebar_w, a.sidebar_hidden), (38, true));
    a.set_sidebar(Some(500), false);
    assert_eq!(a.sidebar_w, ws_ui::SIDEBAR_MAX, "a bad saved value is clamped");
    a.set_sidebar(None, false);
    assert_eq!(a.sidebar_w, ws_ui::SIDEBAR_W);
    // It round-trips through the saved state, and old files still load.
    let state = crate::config::UiState { sidebar_width: Some(34), sidebar_hidden: true, ..Default::default() };
    let back: crate::config::UiState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    assert_eq!((back.sidebar_width, back.sidebar_hidden), (Some(34), true));
    let old: crate::config::UiState = serde_json::from_str(r#"{"query":"x"}"#).unwrap();
    assert_eq!((old.sidebar_width, old.sidebar_hidden), (None, false));
    // A hidden sidebar at start puts the keyboard in the workspace.
    let mut b = WsApp::new(Prefix::Space, None);
    b.set_sidebar(None, true);
    b.synced = true;
    let mut doc = WsDoc::default();
    add_project(&mut doc, "p1", "x");
    b.on_doc(doc);
    assert_eq!(b.focus, Focus::Workspace);
}

// ---- mouse ------------------------------------------------------------------

use crossterm::event::MouseEventKind as K;

fn ev(kind: K, x: u16, y: u16, mods: KeyModifiers) -> MouseEvent {
    MouseEvent { kind, column: x, row: y, modifiers: mods }
}

fn mouse(a: &mut WsApp, kind: K, x: u16, y: u16) -> Option<(String, Vec<u8>)> {
    a.on_mouse(ev(kind, x, y, KeyModifiers::NONE))
}

fn click(a: &mut WsApp, x: u16, y: u16) -> Option<(String, Vec<u8>)> {
    let down = mouse(a, K::Down(MouseButton::Left), x, y);
    mouse(a, K::Up(MouseButton::Left), x, y);
    down
}

/// Output from a pane's program (as if it came over the stream).
fn feed(a: &mut WsApp, pane: &str, bytes: &str) {
    a.on_stream(pane, hc_client::StreamMsg::Data(bytes.as_bytes().to_vec()));
}

/// `n-w1` (left) | `b` (right), both attached. Screen 100x30: sidebar 0..26,
/// panes from x=26, y=1; the border is columns 62 and 63.
fn side_by_side() -> WsApp {
    let mut a = open_w1();
    pk(&mut a, 'v');
    commit(&mut a);
    attach_pending(&mut a);
    a.actions.clear();
    a
}

#[test]
fn hit_test_finds_sidebar_rows_tabs_panes_and_borders() {
    let mut a = side_by_side();
    assert_eq!(a.panes_area, rect(26, 1, 74, 29));
    // Sidebar: top border at row 0, then shosha, frontend, backend, separator, solo, main.
    assert_eq!(a.hit_test(5, 1), Hit::Sidebar("p1".into()));
    assert_eq!(a.hit_test(5, 2), Hit::Sidebar("w1".into()));
    assert_eq!(a.hit_test(5, 4), Hit::Nothing, "separator between projects");
    assert_eq!(a.hit_test(5, 6), Hit::Sidebar("w3".into()));
    assert_eq!(a.hit_test(5, 7), Hit::Nothing, "below the last row");
    assert_eq!(a.hit_test(25, 2), Hit::Nothing, "the sidebar's right divider");
    assert_eq!(a.hit_test(5, 0), Hit::Nothing, "the sidebar's header row");
    // Tabs: one blank, then " 1 shell " (name of the tab), then a blank.
    let name = a.active().unwrap().1.name.clone();
    let width = format!(" 1 {name} ").chars().count() as u16;
    assert_eq!(a.hit_test(26, 0), Hit::Nothing);
    assert_eq!(a.hit_test(27, 0), Hit::Tab(0));
    assert_eq!(a.hit_test(26 + width, 0), Hit::Tab(0));
    assert_eq!(a.hit_test(26 + width + 1, 0), Hit::Nothing);
    // Panes: pane-local cell inside the border, none on it.
    assert_eq!(a.hit_test(30, 5), Hit::Pane { id: "n-w1".into(), cell: Some((3, 3)) });
    assert_eq!(a.hit_test(27, 2), Hit::Pane { id: "n-w1".into(), cell: Some((0, 0)) });
    assert_eq!(a.hit_test(26, 5), Hit::Pane { id: "n-w1".into(), cell: None });
    assert_eq!(a.hit_test(30, 1), Hit::Pane { id: "n-w1".into(), cell: None }, "the title row");
    let right = focused(&a);
    assert_eq!(a.hit_test(70, 5), Hit::Pane { id: right.clone(), cell: Some((6, 3)) });
    assert_eq!(a.hit_test(99, 5), Hit::Pane { id: right, cell: None });
    // The border is the last cell of the left pane and the first of the right.
    for x in [62, 63] {
        let Hit::Border(b) = a.hit_test(x, 10) else { panic!("{x}") };
        assert_eq!((b.index, b.dir, b.at, b.path.clone()), (0, Dir::Horizontal, 63, vec![]));
    }
    assert!(matches!(a.hit_test(61, 10), Hit::Pane { .. }) && matches!(a.hit_test(64, 10), Hit::Pane { .. }));
    // Outside the screen and the banner row.
    assert_eq!(a.hit_test(200, 5), Hit::Nothing);
    a.disconnected = Some("gone".into());
    a.set_screen(rect(0, 0, 100, 30));
    assert_eq!(a.hit_test(70, 0), Hit::Nothing, "the banner");
    assert_eq!(a.hit_test(5, 1), Hit::Nothing);
    assert_eq!(a.hit_test(5, 2), Hit::Sidebar("p1".into()), "everything moved down one row");
    assert_eq!(a.hit_test(70, 1), Hit::Nothing);
    assert_eq!(a.hit_test(27, 3), Hit::Pane { id: "n-w1".into(), cell: Some((0, 0)) });
    a.disconnected = None;
    a.set_screen(rect(0, 0, 100, 30));

    // Hidden sidebar: the panes start at the left edge.
    pk(&mut a, 'b');
    assert_eq!(a.hit_test(5, 5), Hit::Pane { id: "n-w1".into(), cell: Some((4, 3)) });
    assert!(matches!(a.hit_test(0, 5), Hit::Pane { cell: None, .. }));
    // Breadcrumb occupies the left of row 0; tabs start right after it.
    assert_eq!(a.hit_test(1, 0), Hit::Nothing);
    assert_eq!(a.hit_test(ws_ui::tab_cells(&a)[0].0, 0), Hit::Tab(0));
    let Hit::Border(b) = a.hit_test(49, 10) else { panic!() };
    assert_eq!(b.at, 50);
    pk(&mut a, 'b');

    // Zoom: only the focused pane, with full outer border.
    let f = focused(&a);
    pk(&mut a, 'z');
    assert_eq!(a.hit_test(63, 10), Hit::Pane { id: f.clone(), cell: Some((36, 8)) });
    assert_eq!(a.hit_test(26, 10), Hit::Pane { id: f, cell: None });
}

#[test]
fn hit_test_finds_the_borders_of_nested_splits() {
    let a = three_panes();
    // n-w1 | (b over c): the vertical border, and the stacked one in the right half.
    let Hit::Border(v) = a.hit_test(62, 3) else { panic!() };
    assert_eq!((v.dir, v.path.clone()), (Dir::Horizontal, vec![]));
    let rects = a.pane_rects();
    let b = &rects[1].1;
    let y = b.y + b.height; // first row of c
    let Hit::Border(h) = a.hit_test(80, y) else { panic!() };
    assert_eq!((h.dir, h.path.clone(), h.index), (Dir::Vertical, vec![1], 0));
    let Hit::Border(h2) = a.hit_test(80, y - 1) else { panic!() };
    assert_eq!(h, h2);
    // The corner where both meet belongs to the inner split (the nearer one).
    assert!(matches!(a.hit_test(63, y), Hit::Border(Border { dir: Dir::Vertical, .. })));
    assert!(matches!(a.hit_test(63, y - 3), Hit::Border(Border { dir: Dir::Horizontal, .. })));
}

#[test]
fn clicking_the_sidebar_opens_or_folds_and_moves_the_selection() {
    let mut a = app();
    a.set_screen(rect(0, 0, 100, 30));
    // frontend
    assert_eq!(click(&mut a, 5, 2), None);
    assert_eq!(a.open.as_deref(), Some("w1"));
    assert_eq!((a.sel.as_str(), a.focus), ("w1", Focus::Workspace));
    // A project folds, and the selection follows even without opening.
    a.actions.clear();
    click(&mut a, 5, 1);
    assert_eq!((a.sel.as_str(), a.focus), ("p1", Focus::Sidebar));
    assert_eq!(a.open.as_deref(), Some("w1"), "folding doesn't close the open workspace");
    let ops = only_update(&mut a);
    assert_eq!(ops, vec![WsOp::SetCollapsed { id: "p1".into(), collapsed: true }]);
    // The fold takes effect when the document comes back; rows are now
    // shosha, solo, main.
    let mut doc = a.doc.clone();
    apply(&mut doc, &ops[0]).unwrap();
    a.on_doc(doc);
    assert_eq!(ids(&a), ["p1", "p2", "w3"]);
    // Row 1 = p1, row 2 = separator, row 3 = p2, row 4 = w3.
    click(&mut a, 5, 4);
    assert_eq!((a.open.as_deref(), a.sel.as_str()), (Some("w3"), "w3"));
    // The wheel moves the cursor.
    mouse(&mut a, K::ScrollDown, 5, 4);
    assert_eq!(a.sel, "w3");
    mouse(&mut a, K::ScrollUp, 5, 4);
    assert_eq!(a.sel, "p2");
    mouse(&mut a, K::ScrollUp, 5, 4);
    assert_eq!(a.sel, "p1");
    mouse(&mut a, K::ScrollUp, 5, 4);
    assert_eq!(a.sel, "p1", "stops at the top");
    // Other buttons do nothing in the sidebar.
    let before = a.open.clone();
    mouse(&mut a, K::Down(MouseButton::Right), 5, 5);
    assert_eq!((a.open, a.sel.as_str()), (before, "p1"));
}

#[test]
fn clicking_a_tab_switches_to_it() {
    let (mut a, _) = two_tabs();
    a.open_workspace("w1");
    attach_pending(&mut a);
    let cells = ws_ui::tab_cells(&a);
    assert_eq!(cells.len(), 2);
    a.focus = Focus::Sidebar;
    let x = a.screen.x + a.sidebar_cols() + cells[1].0 + 1;
    click(&mut a, x, 0);
    assert_eq!(a.focus, Focus::Workspace);
    let ops = only_update_after(&mut a);
    assert_eq!(ops, vec![WsOp::SetActiveTab { workspace: "w1".into(), index: 1 }]);
    assert_eq!(a.active().unwrap().0.active_tab, 1);
    // The tab that is already active: nothing to write.
    click(&mut a, x, 0);
    assert!(a.actions.iter().all(|x| !matches!(x, Action::Update(_))));

    // With the sidebar hidden, the breadcrumb shifts tabs right; hit-testing stays aligned.
    a.set_sidebar(None, true);
    let cells_hidden = ws_ui::tab_cells(&a);
    assert!(cells_hidden[0].0 > cells[0].0, "breadcrumb offsets tab positions when sidebar is hidden");
    let x0 = a.screen.x + cells_hidden[0].0 + 1;
    click(&mut a, x0, 0);
    let ops = only_update_after(&mut a);
    assert_eq!(ops, vec![WsOp::SetActiveTab { workspace: "w1".into(), index: 0 }]);
    assert_eq!(a.active().unwrap().0.active_tab, 0);
}

#[test]
fn clicking_a_pane_focuses_it_and_sends_nothing_without_mouse_reporting() {
    let mut a = side_by_side();
    let right = focused(&a);
    a.focus = Focus::Sidebar;
    assert_eq!(click(&mut a, 30, 5), None);
    assert_eq!(a.focus, Focus::Workspace);
    assert_eq!(focused(&a), "n-w1");
    assert_eq!(only_update(&mut a), vec![WsOp::SetFocus { pane: "n-w1".into() }]);
    // Already focused: no op. A click on the border of a pane focuses it too.
    click(&mut a, 30, 5);
    assert!(a.actions.is_empty());
    click(&mut a, 99, 5);
    assert_eq!(focused(&a), right);
    assert_eq!(only_update(&mut a), vec![WsOp::SetFocus { pane: right }]);
}

#[test]
fn mouse_reports_go_to_programs_that_asked_for_them() {
    let mut a = side_by_side();
    let right = focused(&a);
    // Left pane: SGR reporting. Click at screen (30, 5): pane-local cell (3, 3).
    feed(&mut a, "n-w1", "\x1b[?1000h\x1b[?1006h");
    let (pane, bytes) = mouse(&mut a, K::Down(MouseButton::Left), 30, 5).unwrap();
    assert_eq!((pane.as_str(), bytes), ("n-w1", b"\x1b[<0;4;4M".to_vec()));
    // The click also moved the focus there.
    assert_eq!(focused(&a), "n-w1");
    // The release (PressRelease mode reports it).
    let (pane, bytes) = mouse(&mut a, K::Up(MouseButton::Left), 30, 5).unwrap();
    assert_eq!((pane.as_str(), bytes), ("n-w1", b"\x1b[<0;4;4m".to_vec()));
    // The right pane doesn't report: its click focuses and sends nothing.
    assert_eq!(click(&mut a, 70, 5), None);
    assert_eq!(focused(&a), right);
    // The border and the title are not the program's.
    assert_eq!(click(&mut a, 30, 1), None);
    // Modifiers and other buttons.
    let r = a.on_mouse(ev(K::Down(MouseButton::Right), 27, 2, KeyModifiers::CONTROL | KeyModifiers::SHIFT));
    assert_eq!(r, Some(("n-w1".into(), b"\x1b[<22;1;1M".to_vec())));
    a.on_mouse(ev(K::Up(MouseButton::Right), 27, 2, KeyModifiers::NONE));
}

#[test]
fn mouse_encodings_follow_what_the_program_chose() {
    let mut a = side_by_side();
    feed(&mut a, "n-w1", "\x1b[?1000h");
    let (_, b) = mouse(&mut a, K::Down(MouseButton::Left), 30, 5).unwrap();
    assert_eq!(b, [0x1b, b'[', b'M', 32, 36, 36], "X10 bytes");
    let (_, b) = mouse(&mut a, K::Up(MouseButton::Left), 30, 5).unwrap();
    assert_eq!(b, [0x1b, b'[', b'M', 35, 36, 36], "a release has no button");
    feed(&mut a, "n-w1", "\x1b[?1005h");
    let (_, b) = mouse(&mut a, K::Down(MouseButton::Left), 60, 5).unwrap();
    assert_eq!(b, [&[0x1b, b'[', b'M', 32][..], "\u{42}".as_bytes(), &[36]].concat(), "UTF-8: 1-based column 34 + 32");
    mouse(&mut a, K::Up(MouseButton::Left), 60, 5);
    // X10 mode `?9`: presses only, no release.
    feed(&mut a, "n-w1", "\x1b[?1005l\x1b[?1000l\x1b[?9h");
    let (_, b) = a.on_mouse(ev(K::Down(MouseButton::Left), 30, 5, KeyModifiers::CONTROL)).unwrap();
    assert_eq!(b[3], 32, "X10 mode has no modifiers");
    assert_eq!(mouse(&mut a, K::Up(MouseButton::Left), 30, 5), None);
    // Off again: nothing goes to the program.
    feed(&mut a, "n-w1", "\x1b[?9l");
    assert_eq!(mouse(&mut a, K::Down(MouseButton::Left), 30, 5), None);
}

#[test]
fn a_press_is_followed_until_release_wherever_the_pointer_goes() {
    let mut a = side_by_side();
    let right = focused(&a);
    feed(&mut a, "n-w1", "\x1b[?1002h\x1b[?1006h");
    mouse(&mut a, K::Down(MouseButton::Left), 30, 5).unwrap();
    // Dragging inside, then far into the other pane and off the screen.
    let (p, b) = mouse(&mut a, K::Drag(MouseButton::Left), 31, 5).unwrap();
    assert_eq!((p.as_str(), b), ("n-w1", b"\x1b[<32;5;4M".to_vec()));
    let (p, b) = mouse(&mut a, K::Drag(MouseButton::Left), 80, 40).unwrap();
    assert_eq!(p, "n-w1", "the right pane doesn't get it");
    // Clamped to the last cell of the left pane: its inner size is 35 x 26.
    let (w, h) = a.slots["n-w1"].size;
    assert_eq!(b, format!("\x1b[<32;{w};{h}M").into_bytes());
    let (p, b) = mouse(&mut a, K::Up(MouseButton::Left), 80, 40).unwrap();
    assert_eq!(p, "n-w1");
    assert_eq!(b, format!("\x1b[<0;{w};{h}m").into_bytes());
    // After the release a drag belongs to nobody.
    assert_eq!(mouse(&mut a, K::Drag(MouseButton::Left), 31, 5), None);
    assert_eq!(mouse(&mut a, K::Up(MouseButton::Left), 31, 5), None);
    assert_eq!(focused(&a), "n-w1");
    let _ = right;
}

#[test]
fn motion_is_sent_only_in_the_modes_that_ask_for_it() {
    let mut a = side_by_side();
    // PressRelease: no drag events.
    feed(&mut a, "n-w1", "\x1b[?1000h\x1b[?1006h");
    mouse(&mut a, K::Down(MouseButton::Left), 30, 5).unwrap();
    assert_eq!(mouse(&mut a, K::Drag(MouseButton::Left), 31, 5), None);
    mouse(&mut a, K::Up(MouseButton::Left), 31, 5).unwrap();
    // ButtonMotion: drags, but not a bare move.
    feed(&mut a, "n-w1", "\x1b[?1002h");
    mouse(&mut a, K::Down(MouseButton::Left), 30, 5).unwrap();
    assert!(mouse(&mut a, K::Drag(MouseButton::Left), 31, 5).is_some());
    mouse(&mut a, K::Up(MouseButton::Left), 31, 5).unwrap();
    assert_eq!(mouse(&mut a, K::Moved, 32, 6), None);
    // AnyMotion: bare moves, in the pane under the pointer only.
    feed(&mut a, "n-w1", "\x1b[?1003h");
    let (p, b) = mouse(&mut a, K::Moved, 32, 6).unwrap();
    assert_eq!((p.as_str(), b), ("n-w1", b"\x1b[<35;6;5M".to_vec()));
    assert_eq!(mouse(&mut a, K::Moved, 70, 6), None, "the other pane has no reporting");
    assert_eq!(mouse(&mut a, K::Moved, 26, 6), None, "the border");
}

fn numbered(n: usize) -> String {
    (1..=n).map(|i| format!("line{i}\r\n")).collect()
}

fn clipboard(a: &mut WsApp) -> Vec<String> {
    a.actions.iter().filter_map(|x| if let Action::Clipboard(t) = x { Some(t.clone()) } else { None }).collect()
}

#[test]
fn copy_mode_takes_the_keys_and_copies_to_the_clipboard() {
    let mut a = side_by_side();
    let right = focused(&a);
    feed(&mut a, &right, &numbered(60));
    pk(&mut a, 'c');
    assert!(a.copy_of(&right).is_some());
    // Keys move the cursor instead of reaching the program.
    assert_eq!(a.on_key(key('k')), None);
    assert_eq!(a.on_key(key('V')), None);
    assert_eq!(a.on_key(key('k')), None);
    assert_eq!(a.on_paste("pasted"), None, "no paste into a pane in copy mode");
    assert_eq!(a.on_key(key('y')), None);
    assert!(a.copy.is_none(), "y leaves");
    assert_eq!(clipboard(&mut a), ["line59\nline60"]);
    assert!(a.current_flash().is_some_and(|(m, e)| !e && m == "copied 2 lines"));
    // Back to the live screen: keys reach the program again.
    assert!(matches!(a.on_key(key('k')), Some(Out::Key(_))));
}

#[test]
fn copy_mode_ends_when_the_pane_loses_the_focus_or_its_size() {
    let mut a = side_by_side();
    let right = focused(&a);
    feed(&mut a, &right, &numbered(60));
    let screen = |a: &WsApp| a.slots[&right].view.as_ref().unwrap().parser.screen().scrollback();
    pk(&mut a, 'c');
    a.on_key(KeyEvent::from(KeyCode::PageUp));
    assert!(screen(&a) > 0);
    pk(&mut a, 'h');
    assert!(a.copy.is_none());
    assert_eq!(screen(&a), 0, "the pane shows its live screen again");

    pk(&mut a, 'l');
    pk(&mut a, 'c');
    assert!(a.copy.is_some());
    pk(&mut a, 'H');
    commit(&mut a);
    assert!(a.copy.is_none(), "a resize renumbers the lines");

    // ctrl+b PageUp starts it a page up.
    prefix_key(&mut a, KeyEvent::from(KeyCode::PageUp));
    assert!(a.copy.is_some() && screen(&a) > 0);
    a.on_key(key('q'));
    assert!(a.copy.is_none());
}

#[test]
fn the_wheel_scrolls_a_shell_back_and_leaves_at_the_bottom() {
    let mut a = side_by_side();
    let right = focused(&a);
    feed(&mut a, "n-w1", &numbered(60));
    // Over the left pane (not focused): it takes the focus and scrolls.
    assert_eq!(mouse(&mut a, K::ScrollUp, 30, 5), None);
    assert_eq!(focused(&a), "n-w1");
    assert!(a.copy_of("n-w1").is_some_and(|c| c.from_wheel));
    let up = |a: &WsApp| a.slots["n-w1"].view.as_ref().unwrap().parser.screen().scrollback();
    assert_eq!(up(&a), WHEEL_LINES);
    mouse(&mut a, K::ScrollUp, 30, 5);
    assert_eq!(up(&a), 2 * WHEEL_LINES);
    // New output doesn't pull the view down.
    feed(&mut a, "n-w1", "more\r\n");
    assert_eq!(up(&a), 2 * WHEEL_LINES + 1);
    mouse(&mut a, K::ScrollDown, 30, 5);
    mouse(&mut a, K::ScrollDown, 30, 5);
    mouse(&mut a, K::ScrollDown, 30, 5);
    assert!(a.copy.is_none(), "back at the bottom");
    assert_eq!(up(&a), 0);
    // A shell with no history yet: nothing to do.
    assert_eq!(mouse(&mut a, K::ScrollUp, 70, 5), None);
    assert!(a.copy.is_none());
    let _ = right;
}

#[test]
fn dragging_in_copy_mode_selects() {
    let mut a = side_by_side();
    let right = focused(&a);
    feed(&mut a, &right, "first line\r\nsecond line\r\n");
    pk(&mut a, 'c');
    // The right pane starts at x=63 (inner x=64), y=1 (inner y=2) on the right.
    assert_eq!(mouse(&mut a, K::Down(MouseButton::Left), 64 + 6, 2), None);
    assert_eq!(mouse(&mut a, K::Drag(MouseButton::Left), 64 + 5, 3), None);
    mouse(&mut a, K::Up(MouseButton::Left), 64 + 5, 3);
    a.on_key(key('y'));
    assert_eq!(clipboard(&mut a), ["line\nsecond"]);
}

#[test]
fn the_wheel_goes_to_mouse_programs_else_arrows_on_the_alternate_screen() {
    let mut a = side_by_side();
    let right = focused(&a);
    // Nothing: a plain shell has no scrollback to move yet.
    assert_eq!(mouse(&mut a, K::ScrollUp, 70, 5), None);
    // A program with reporting gets wheel events, in the pane under the pointer.
    feed(&mut a, "n-w1", "\x1b[?1000h\x1b[?1006h");
    let (p, b) = mouse(&mut a, K::ScrollUp, 30, 5).unwrap();
    assert_eq!((p.as_str(), b), ("n-w1", b"\x1b[<64;4;4M".to_vec()));
    let (_, b) = mouse(&mut a, K::ScrollDown, 30, 5).unwrap();
    assert_eq!(b, b"\x1b[<65;4;4M");
    assert_eq!(focused(&a), right, "the wheel doesn't move the focus");
    // Alternate screen without reporting: three arrows.
    feed(&mut a, &right, "\x1b[?1049h");
    let (p, b) = mouse(&mut a, K::ScrollUp, 70, 5).unwrap();
    assert_eq!((p, b), (right.clone(), b"\x1b[A\x1b[A\x1b[A".to_vec()));
    let (_, b) = mouse(&mut a, K::ScrollDown, 70, 5).unwrap();
    assert_eq!(b, b"\x1b[B\x1b[B\x1b[B");
    // Application cursor keys.
    feed(&mut a, &right, "\x1b[?1h");
    let (_, b) = mouse(&mut a, K::ScrollUp, 70, 5).unwrap();
    assert_eq!(b, b"\x1bOA\x1bOA\x1bOA");
    // Sideways does nothing there; the border neither.
    assert_eq!(mouse(&mut a, K::ScrollLeft, 70, 5), None);
    assert_eq!(mouse(&mut a, K::ScrollUp, 99, 5), None);
    // An ended program gets nothing.
    a.on_stream(&right, hc_client::StreamMsg::Closed(None));
    assert_eq!(mouse(&mut a, K::ScrollUp, 70, 5), None);
}

#[test]
fn dragging_a_border_resizes_locally_and_writes_once_on_release() {
    let mut a = side_by_side();
    let right = focused(&a);
    let widths = |a: &WsApp| a.pane_rects().iter().map(|(_, r)| r.width).collect::<Vec<_>>();
    assert_eq!(widths(&a), [37, 37]);
    assert_eq!(mouse(&mut a, K::Down(MouseButton::Left), 63, 5), None);
    assert_eq!(focused(&a), right, "grabbing a border doesn't focus anything");
    mouse(&mut a, K::Drag(MouseButton::Left), 56, 5);
    assert_eq!(widths(&a), [30, 44], "the border follows the pointer at once");
    // The terminals hear about it, but the document does not, yet.
    assert!(a.actions.iter().any(|x| matches!(x, Action::Resize { pane, cols, .. } if pane == "n-w1" && *cols == 28)));
    assert!(a.actions.iter().all(|x| !matches!(x, Action::Update(_))));
    assert_eq!(a.slots["n-w1"].size.0, 28);
    mouse(&mut a, K::Drag(MouseButton::Left), 50, 9);
    mouse(&mut a, K::Drag(MouseButton::Left), 52, 9);
    assert_eq!(widths(&a), [26, 48]);
    assert!(a.actions.iter().all(|x| !matches!(x, Action::Update(_))));
    mouse(&mut a, K::Up(MouseButton::Left), 52, 9);
    let ops = only_update_after(&mut a);
    let tab = a.active().unwrap().1.id.clone();
    assert_eq!(ops, vec![WsOp::SetSizes { tab, path: vec![], sizes: vec![26, 48] }]);
    // The echo of the document keeps the sizes.
    commit(&mut a);
    assert_eq!(widths(&a), [26, 48]);
    // A plain click on the border changes nothing.
    mouse(&mut a, K::Down(MouseButton::Left), 51, 5);
    mouse(&mut a, K::Up(MouseButton::Left), 51, 5);
    assert!(a.actions.iter().all(|x| !matches!(x, Action::Update(_))));
    assert_eq!(widths(&a), [26, 48]);
}

/// The updates among the actions, which must be exactly one batch.
fn only_update_after(a: &mut WsApp) -> Vec<WsOp> {
    let updates: Vec<Vec<WsOp>> =
        std::mem::take(&mut a.actions).into_iter().filter_map(|x| if let Action::Update(o) = x { Some(o) } else { None }).collect();
    assert_eq!(updates.len(), 1, "{updates:?}");
    updates.into_iter().next().unwrap()
}

#[test]
fn a_border_drag_keeps_both_sides_at_five_percent_and_grabs_without_a_jump() {
    let mut a = side_by_side();
    let widths = |a: &WsApp| a.pane_rects().iter().map(|(_, r)| r.width).collect::<Vec<_>>();
    // Grab the left pane's last column (62): no jump when it starts moving.
    mouse(&mut a, K::Down(MouseButton::Left), 62, 5);
    mouse(&mut a, K::Drag(MouseButton::Left), 62, 5);
    assert_eq!(widths(&a), [37, 37]);
    mouse(&mut a, K::Drag(MouseButton::Left), 0, 5);
    assert_eq!(widths(&a), [4, 70], "5% of 74 columns, rounded up");
    mouse(&mut a, K::Drag(MouseButton::Left), 500, 5);
    assert_eq!(widths(&a), [70, 4]);
    mouse(&mut a, K::Up(MouseButton::Left), 500, 5);
    assert_eq!(only_update_after(&mut a).len(), 1);
}

#[test]
fn a_nested_border_resizes_only_its_own_split() {
    let mut a = three_panes();
    let rects = a.pane_rects();
    let (b, c) = (rects[1].1, rects[2].1);
    assert_eq!(b.height + c.height, 29);
    let y = c.y;
    mouse(&mut a, K::Down(MouseButton::Left), 80, y);
    mouse(&mut a, K::Drag(MouseButton::Left), 80, 8);
    mouse(&mut a, K::Up(MouseButton::Left), 80, 8);
    let ops = only_update_after(&mut a);
    let WsOp::SetSizes { path, sizes, .. } = &ops[0] else { panic!("{ops:?}") };
    assert_eq!(path, &vec![1]);
    assert_eq!(sizes, &vec![7, 22]);
    let after = a.pane_rects();
    assert_eq!(after[0].1, rects[0].1, "the left pane is untouched");
    assert_eq!((after[1].1.height, after[2].1.height), (7, 22));
    assert_eq!(after[1].1.width, b.width);
}

#[test]
fn dialogs_keep_the_mouse_out_of_the_panes() {
    let mut a = side_by_side();
    feed(&mut a, "n-w1", "\x1b[?1003h\x1b[?1006h");
    a.dialog = Some(Dialog::Help(0));
    for kind in [K::Down(MouseButton::Left), K::Up(MouseButton::Left), K::Drag(MouseButton::Left), K::Moved, K::ScrollUp] {
        assert_eq!(mouse(&mut a, kind, 30, 5), None);
    }
    assert_eq!(mouse(&mut a, K::Down(MouseButton::Left), 5, 2), None);
    assert!(matches!(a.dialog, Some(Dialog::Help(_))), "a click outside closes nothing");
    assert!(a.actions.is_empty());
    // A drag that was underway is dropped when a dialog appears.
    a.dialog = None;
    mouse(&mut a, K::Down(MouseButton::Left), 30, 5).unwrap();
    a.dialog = Some(Dialog::Help(0));
    assert_eq!(mouse(&mut a, K::Up(MouseButton::Left), 30, 5), None);
    a.dialog = None;
    assert_eq!(mouse(&mut a, K::Drag(MouseButton::Left), 31, 5), None);
}

#[test]
fn the_mouse_without_a_workspace_is_harmless() {
    let mut a = app();
    a.set_screen(rect(0, 0, 100, 30));
    for kind in [K::Down(MouseButton::Left), K::Drag(MouseButton::Left), K::Up(MouseButton::Left), K::Moved, K::ScrollDown] {
        assert_eq!(mouse(&mut a, kind, 60, 10), None);
        assert_eq!(mouse(&mut a, kind, 30, 0), None);
    }
    assert!(a.actions.is_empty());
}

#[test]
fn prefix_ctrl_l_requests_redraw_and_resyncs_visible_panes() {
    let mut a = side_by_side();
    a.actions.clear();
    prefix_key(&mut a, KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    assert!(a.actions.iter().any(|act| matches!(act, Action::Redraw)));
    assert!(a.actions.iter().any(|act| matches!(act, Action::Open { plan: Plan::Attach { pane, .. }, .. } if pane == "n-w1")));
}

fn agent_term(addr: &str, state: &str, kind: Option<&str>, msg: &str, progress: Option<u8>, status_ms: u64) -> Terminal {
    let mut t = terminal(addr, true);
    t.status = Some(hc_client::Status {
        state: state.into(),
        app: "claude".into(),
        kind: kind.map(str::to_string),
        msg: msg.into(),
        progress,
        title: String::new(),
    });
    t.status_ms = Some(status_ms);
    t.turn = 3;
    t
}

#[test]
fn inbox_sorts_by_agent_priority_and_fetches_preview() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w1".into(), terminal: Some("t1".into()) }).unwrap();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w2".into(), terminal: Some("t2".into()) }).unwrap();
    a.on_doc(doc);
    a.on_watch(&WatchMsg::Snapshot {
        seq: 1,
        terminals: vec![
            agent_term("t1", "working", None, "running tests", Some(50), 1000),
            agent_term("t2", "blocked", Some("permission"), "Allow Bash?", None, 2000),
        ],
    });
    a.actions.clear();

    // Open inbox via prefix `i`: blocked `t2` must sort ahead of working `t1`.
    pk(&mut a, 'i');
    assert!(matches!(a.dialog, Some(Dialog::Inbox(_))));
    let entries = a.inbox_entries(false);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].addr, "t2");
    assert_eq!(entries[1].addr, "t1");
    assert!(a.actions.iter().any(|act| matches!(act, Action::ReadPreview { addr, .. } if addr == "t2")));

    // Receive preview for `t2`, then move cursor down to `t1` -> fetches `t1` preview.
    a.on_preview("t2", Ok("Allow Bash command? (y/n)".into()));
    if let Some(Dialog::Inbox(inbox)) = &a.dialog {
        assert_eq!(inbox.preview.as_ref().unwrap().as_ref().unwrap(), "Allow Bash command? (y/n)");
    }
    a.actions.clear();
    a.on_key(key('j'));
    assert!(a.actions.iter().any(|act| matches!(act, Action::ReadPreview { addr, .. } if addr == "t1")));
}

#[test]
fn inbox_quick_approve_reply_interrupt_and_jump() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w2".into(), terminal: Some("t2".into()) }).unwrap();
    a.on_doc(doc);
    a.on_watch(&WatchMsg::Snapshot {
        seq: 1,
        terminals: vec![agent_term("t2", "blocked", Some("permission"), "Allow Bash?", None, 2000)],
    });
    pk(&mut a, 'i');
    a.actions.clear();

    // Quick approve (`y`) sends `["y", "enter"]`.
    a.on_key(key('y'));
    assert!(matches!(&a.actions[..], [Action::SendKeys { addr, keys }] if addr == "t2" && keys == &["y", "enter"]));
    a.actions.clear();

    // Quick-reply (`s`, type text, `Enter`) sends `SendText` with `force: true`.
    a.on_key(key('s'));
    for ch in "go ahead".chars() {
        a.on_key(key(ch));
    }
    a.on_key(code(KeyCode::Enter));
    assert!(matches!(&a.actions[..], [Action::SendText { addr, text, force: true }] if addr == "t2" && text == "go ahead"));
    a.actions.clear();

    // Interrupt (`Ctrl+C`) emits `Action::Interrupt`.
    a.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(matches!(&a.actions[..], [Action::Interrupt { addr }] if addr == "t2"));
    a.actions.clear();

    // `Enter` closes the inbox and jumps straight to workspace `w2` and pane `n-w2`.
    a.on_key(code(KeyCode::Enter));
    assert!(a.dialog.is_none());
    assert_eq!(a.open.as_deref(), Some("w2"));
    assert_eq!(a.focus, Focus::Workspace);
}

#[test]
fn inbox_toggles_all_live_terminals_including_unmanaged() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w1".into(), terminal: Some("t1".into()) }).unwrap();
    a.on_doc(doc);
    let mut unmanaged = terminal("t9", true);
    unmanaged.parent = Some("t1".into());
    a.on_watch(&WatchMsg::Snapshot {
        seq: 1,
        terminals: vec![
            agent_term("t1", "working", None, "building", None, 1000),
            unmanaged,
        ],
    });
    assert_eq!(a.inbox_entries(false).len(), 1);
    assert_eq!(a.inbox_entries(true).len(), 2);

    pk(&mut a, 'i');
    a.on_key(key('u'));
    let Some(Dialog::Inbox(inbox)) = &a.dialog else { panic!() };
    assert!(inbox.show_all);
}

#[test]
fn format_elapsed_formats_units_cleanly() {
    assert_eq!(format_elapsed(None, 10_000), None);
    assert_eq!(format_elapsed(Some(0), 10_000), None);
    assert_eq!(format_elapsed(Some(1_000), 13_000).as_deref(), Some("12s"));
    assert_eq!(format_elapsed(Some(1), 180_001).as_deref(), Some("3m"));
    assert_eq!(format_elapsed(Some(1_000), 7_201_000).as_deref(), Some("2h"));
    assert_eq!(format_elapsed(Some(1_000), 172_801_000).as_deref(), Some("2d"));
}

#[test]
fn an_older_doc_arriving_late_does_not_replace_a_newer_one() {
    let mut a = app();
    let mut newer = a.doc.clone();
    newer.version = 6;
    add_project(&mut newer, "p3", "late");
    let older = WsDoc { version: 5, ..a.doc.clone() };
    a.on_doc(newer);
    a.on_doc(older);
    assert!(a.doc.project("p3").is_some(), "the v5 reply finished last but v6 stays");
    // After the core went away its versions may start over.
    a.on_watch(&WatchMsg::Disconnected { error: "gone".into() });
    a.on_doc(WsDoc { version: 1, ..WsDoc::default() });
    assert!(a.doc.projects.is_empty());
}

#[test]
fn snapshot_before_first_doc_does_not_fire_stale_alerts() {
    let mut a = WsApp::new(Prefix::Space, None);
    let mut doc = WsDoc::default();
    add_project(&mut doc, "p1", "app");
    add_ws(&mut doc, "p1", "w1", "web");
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w1".into(), terminal: Some("t1".into()) }).unwrap();

    // Watcher snapshot arrives before the doc has loaded, with w1 already done.
    assert!(a.on_watch(&WatchMsg::Snapshot {
        seq: 1,
        terminals: vec![agent_term("t1", "done", None, "finished", None, 1000)],
    }).is_empty());
    a.on_doc(doc);

    // An unrelated terminal creation must not fire a stale alert for w1.
    let alerts = a.on_watch(&WatchMsg::Event(hc_client::Event {
        seq: 2,
        terminal: Some("t2".into()),
        data: EventData::Created(Box::new(terminal("t2", true))),
    }));
    assert!(alerts.is_empty(), "expected no stale alerts, got {} alerts", alerts.len());
}

#[test]
fn inbox_enter_on_hidden_pane_unhides_and_focuses_it() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SplitPane { pane: "n-w1".into(), dir: Dir::Horizontal, new_id: "n-hidden".into() }).unwrap();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-hidden".into(), terminal: Some("t-hid".into()) }).unwrap();
    apply(&mut doc, &WsOp::HideOthers { pane: "n-w1".into() }).unwrap();
    a.on_doc(doc);
    a.on_watch(&WatchMsg::Snapshot {
        seq: 1,
        terminals: vec![agent_term("t-hid", "blocked", Some("permission"), "approve?", None, 2000)],
    });
    a.actions.clear();

    pk(&mut a, 'i');
    a.on_key(code(KeyCode::Enter));
    assert!(a.dialog.is_none());
    let ops = commit(&mut a);
    assert!(ops.iter().any(|op| matches!(op, WsOp::Unhide { .. })), "{ops:?}");
    assert!(ops.iter().any(|op| matches!(op, WsOp::SetFocus { pane } if pane == "n-hidden")), "{ops:?}");
    assert_eq!(a.focused_pane().as_deref(), Some("n-hidden"));
}

#[test]
fn restart_panes_also_restarts_hidden_panes() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SplitPane { pane: "n-w1".into(), dir: Dir::Horizontal, new_id: "n-hid".into() }).unwrap();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-hid".into(), terminal: Some("t-hid".into()) }).unwrap();
    apply(&mut doc, &WsOp::HideOthers { pane: "n-w1".into() }).unwrap();
    a.on_doc(doc);
    a.on_watch(&WatchMsg::Snapshot {
        seq: 1,
        terminals: vec![terminal("t-hid", true)],
    });
    a.actions.clear();

    a.restart_panes(&["n-hid".into()]);
    assert!(a.actions.iter().any(|x| matches!(x, Action::Start { pane, .. } if pane == "n-hid")), "{:?}", a.actions);
    assert!(a.actions.iter().any(|x| matches!(x, Action::Kill(v) if v == &["t-hid".to_string()])), "{:?}", a.actions);
}

#[test]
fn failed_update_requests_doc_reload_and_stale_doc_events_are_skipped() {
    let mut a = app();
    let mut doc = a.doc.clone();
    doc.version = 5;
    a.on_doc(doc);
    a.actions.clear();

    a.on_update_err("conflict");
    assert!(a.current_flash().is_some_and(|(m, err)| err && m == "conflict"));
    assert!(a.actions.iter().any(|x| matches!(x, Action::LoadDoc)));
    a.actions.clear();

    // Same-version doc event (our own write) skips redundant LoadDoc; newer triggers it.
    a.on_watch(&WatchMsg::Event(hc_client::Event {
        seq: 10,
        terminal: None,
        data: EventData::Doc { name: workspace::DOC_NAME.into(), version: 5 },
    }));
    assert!(!a.actions.iter().any(|x| matches!(x, Action::LoadDoc)));
    a.on_watch(&WatchMsg::Event(hc_client::Event {
        seq: 11,
        terminal: None,
        data: EventData::Doc { name: workspace::DOC_NAME.into(), version: 6 },
    }));
    assert!(a.actions.iter().any(|x| matches!(x, Action::LoadDoc)));
}

#[test]
fn complete_dir_stops_at_common_prefix_before_entering_first_match() {
    let root = std::env::temp_dir().join(format!("hiero-complete-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("api")).unwrap();
    std::fs::create_dir_all(root.join("api-v2")).unwrap();
    std::fs::create_dir_all(root.join("zeta")).unwrap();

    // Typing `a` completes to the common prefix `api` without a trailing separator.
    let first = dialogs::complete_dir(&root.join("a").to_string_lossy()).unwrap();
    assert_eq!(first, root.join("api").to_string_lossy());
    // Pressing Ctrl+N again at `api` enters `api/` (first match).
    let second = dialogs::complete_dir(&first).unwrap();
    assert_eq!(second, format!("{}{}", root.join("api").to_string_lossy(), std::path::MAIN_SEPARATOR));
    // A unique match appends the separator immediately.
    let unique = dialogs::complete_dir(&root.join("z").to_string_lossy()).unwrap();
    assert_eq!(unique, format!("{}{}", root.join("zeta").to_string_lossy(), std::path::MAIN_SEPARATOR));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn status_alerts_include_detail_and_respect_mute_active() {
    let mut a = app();
    let mut doc = a.doc.clone();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w1".into(), terminal: Some("t1".into()) }).unwrap();
    apply(&mut doc, &WsOp::SetTerminal { pane: "n-w2".into(), terminal: Some("t2".into()) }).unwrap();
    a.on_doc(doc);
    a.open = Some("w1".into());
    a.mute_active = true;
    a.set.terminals.insert("t1".into(), terminal("t1", true));
    a.set.terminals.insert("t2".into(), terminal("t2", true));
    assert!(a.status_alerts().is_empty());

    let mut t1 = terminal("t1", true);
    t1.status = Some(hc_client::Status {
        state: "blocked".into(),
        app: "claude-code".into(),
        kind: Some("permission".into()),
        msg: "approve Bash".into(),
        progress: None,
        title: String::new(),
    });
    let mut t2 = terminal("t2", true);
    t2.status = Some(hc_client::Status {
        state: "blocked".into(),
        app: "claude-code".into(),
        kind: Some("permission".into()),
        msg: "approve Edit".into(),
        progress: None,
        title: String::new(),
    });
    a.set.terminals.insert("t1".into(), t1);
    a.set.terminals.insert("t2".into(), t2);

    let alerts = a.status_alerts();
    assert_eq!(alerts.len(), 1, "active workspace w1 should be muted");
    assert!(alerts[0].body.contains("shosha › backend — permission: approve Edit"), "{}", alerts[0].body);
}

#[test]
fn inbox_auto_refreshes_preview_and_adopts_unmanaged_terminal() {
    let mut a = app();
    open_attached(&mut a, "w1");
    a.client_up = true;
    let mut unmanaged = terminal("t99", true);
    unmanaged.name = Some("helper".into());
    unmanaged.status = Some(hc_client::Status {
        state: "working".into(),
        app: "codex".into(),
        kind: None,
        msg: "running".into(),
        progress: None,
        title: String::new(),
    });
    a.set.terminals.insert("t99".into(), unmanaged);

    a.open_inbox();
    a.on_preview("t99", Ok("existing preview".into()));
    a.actions.clear();

    // 1s tick re-requests preview without wiping the existing preview text.
    a.on_tick();
    assert!(a.actions.iter().any(|x| matches!(x, Action::ReadPreview { addr, .. } if addr == "t99")));
    let Some(Dialog::Inbox(inbox)) = &a.dialog else { panic!("inbox closed") };
    assert_eq!(inbox.preview.as_ref().and_then(|r| r.as_ref().ok()).map(String::as_str), Some("existing preview"));

    // Pressing `p` adopts the unmanaged terminal into a split in the active workspace and attaches to it.
    a.actions.clear();
    a.on_key(key('p'));
    assert!(a.dialog.is_none());
    let ops: Vec<WsOp> = a
        .actions
        .iter()
        .filter_map(|x| if let Action::Update(ops) = x { Some(ops.clone()) } else { None })
        .flatten()
        .collect();
    assert!(ops.iter().any(|op| matches!(op, WsOp::SplitPane { .. })));
    assert!(ops.iter().any(|op| matches!(op, WsOp::SetTerminal { terminal: Some(t), .. } if t == "t99")));
    assert!(a.actions.iter().any(|x| matches!(x, Action::Open { plan: Plan::Attach { addr, .. }, .. } if addr == "t99")));
}

#[test]
fn worktree_form_toggles_autofills_and_delete_emits_worktree_action() {
    let tmp = std::env::temp_dir().join(format!("hiero-wt-form-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let repo = tmp.join("demo");
    std::fs::create_dir_all(&repo).unwrap();
    let run = |args: &[&str]| {
        let o = std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
        assert!(o.status.success(), "{args:?}");
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.email", "t@e.com"]);
    run(&["config", "user.name", "T"]);
    std::fs::write(repo.join("a"), "1").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "init"]);

    let mut a = app();
    let mut doc = WsDoc::default();
    apply(&mut doc, &WsOp::AddProject { id: "p1".into(), name: "demo".into(), root: repo.to_string_lossy().into_owned() }).unwrap();
    apply(&mut doc, &WsOp::AddWorkspace {
        project: "p1".into(), id: "w1".into(), name: "wt-ws".into(),
        folder: tmp.join("demo.worktrees").join("wt-ws").to_string_lossy().into_owned(),
        tab_id: "t1".into(), pane_id: "n1".into(),
    }).unwrap();
    apply(&mut doc, &WsOp::SetWorktree {
        id: "w1".into(),
        worktree: Some(workspace::Worktree { repo: repo.to_string_lossy().into_owned(), branch: "feat-1".into() }),
    }).unwrap();
    a.on_doc(doc);
    a.sel = "p1".into();
    a.actions.clear();

    // Open Add Workspace form in git repo: has name, worktree toggle, folder.
    a.add_workspace_form();
    let Some(Dialog::Form(f)) = &a.dialog else { panic!("form") };
    assert_eq!(f.fields.len(), 3);
    assert_eq!(f.fields[1].toggle, Some(false));

    // Type name `feat-a`, tab to worktree toggle, press Space -> branch field appears and folder auto-fills.
    for ch in "feat-a".chars() {
        a.on_key(key(ch));
    }
    a.on_key(code(KeyCode::Tab));
    a.on_key(key(' '));
    let Some(Dialog::Form(f)) = &a.dialog else { panic!("form") };
    assert_eq!(f.fields.len(), 4);
    assert_eq!(f.fields[1].toggle, Some(true));
    assert!(f.fields[2].input.value().ends_with("feat-a"), "{}", f.fields[2].input.value());
    assert_eq!(f.fields[3].input.value(), "feat-a");

    // Submit emits CreateWorktreeWorkspace.
    a.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(a.actions.iter().any(|x| matches!(x, Action::CreateWorktreeWorkspace { branch, .. } if branch == "feat-a")));

    // Delete confirm on a worktree workspace with `w` emits DeleteWorktreeWorkspace.
    a.actions.clear();
    a.sel = "w1".into();
    a.delete_confirm();
    a.on_key(key('w'));
    assert!(a.actions.iter().any(|x| matches!(x, Action::DeleteWorktreeWorkspace { branch, .. } if branch == "feat-1")));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn workflow_modal_customizes_and_runs_per_workspace() {
    let mut doc = WsDoc::default();
    apply(&mut doc, &WsOp::AddProject { id: "p1".into(), name: "proj".into(), root: "/tmp".into() }).unwrap();
    apply(&mut doc, &WsOp::AddWorkspace {
        project: "p1".into(),
        id: "w1".into(),
        name: "api".into(),
        folder: "/tmp".into(),
        tab_id: "t1".into(),
        pane_id: "n1".into(),
    })
    .unwrap();
    let mut a = WsApp::new(Prefix::Ctrl('b'), Some("w1".into()));
    a.on_doc(doc.clone());
    a.actions.clear();

    // Open via prefix `f`.
    a.on_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
    a.on_key(key('f'));
    assert!(matches!(a.dialog, Some(Dialog::Workflow(ref m)) if m.workspace == "w1" && m.cursor == 0));

    // Edit stage 0 (`plan`): toggle approve off (field 3) and save with Ctrl+S.
    a.on_key(key('e'));
    let Some(Dialog::Form(f)) = &a.dialog else { panic!("stage form") };
    assert_eq!(f.fields[0].input.value(), "plan");
    assert_eq!(f.fields[3].toggle, Some(true));
    for _ in 0..3 {
        a.on_key(code(KeyCode::Tab));
    }
    a.on_key(key(' '));
    a.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(matches!(a.dialog, Some(Dialog::Workflow(_))));
    let ops = only_update(&mut a);
    let [WsOp::SetWorkflow { id, workflow: Some(spec) }] = &ops[..] else { panic!("{ops:?}") };
    assert_eq!(id, "w1");
    assert!(!spec.stages[0].approve);
    apply(&mut doc, &ops[0]).unwrap();
    a.on_doc(doc.clone());

    // Reorder stage 0 down with `J`.
    a.actions.clear();
    a.on_key(key('J'));
    let ops = only_update(&mut a);
    let [WsOp::SetWorkflow { workflow: Some(spec), .. }] = &ops[..] else { panic!("{ops:?}") };
    assert_eq!(spec.stages[0].name, "code");
    assert_eq!(spec.stages[1].name, "plan");

    // Reset to default with `R`.
    a.actions.clear();
    a.on_key(key('R'));
    assert_eq!(only_update(&mut a), [WsOp::SetWorkflow { id: "w1".into(), workflow: None }]);

    // Run workflow with `r`.
    a.actions.clear();
    a.on_key(key('r'));
    for ch in "add tests".chars() {
        a.on_key(key(ch));
    }
    a.on_key(code(KeyCode::Enter));
    assert!(a.actions.iter().any(|x| matches!(x, Action::WorkflowStart { workspace, task, .. } if workspace == "w1" && task == "add tests")));

    // WaitingApproval gate can be approved with `y`.
    let mut wf = crate::workflow::WorkflowDoc::default();
    wf.runs.insert("w1".into(), crate::workflow::WorkflowRun {
        id: "r1".into(),
        workspace: "w1".into(),
        tab: "t1".into(),
        task: "add tests".into(),
        run_dir: "/tmp/.hiero/runs/r1".into(),
        stages: crate::workflow::WorkflowSpec::default_spec().stages,
        stage: 1,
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
        status: crate::workflow::RunStatus::WaitingApproval,
        driver: a.driver_id.clone(),
        note: "plan done".into(),
    });
    a.on_workflow_done("w1", Ok(wf));
    a.actions.clear();
    a.open_workflow();
    a.on_key(key('y'));
    assert!(a.actions.iter().any(|x| matches!(x, Action::WorkflowAdvance { workspace, stage: 1, retry: false, .. } if workspace == "w1")));
}
