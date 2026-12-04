use super::ops::share_for;
use super::*;
use ratatui::layout::Rect;
use serde_json::json;

fn ok(doc: &mut WsDoc, op: WsOp) {
    apply(doc, &op).unwrap_or_else(|e| panic!("{op:?}: {e}"));
}

fn s(x: &str) -> String {
    x.to_string()
}

#[test]
fn parse_env_reads_lines() {
    let m = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (s(k), s(v))).collect::<BTreeMap<_, _>>();
    assert_eq!(parse_env("A=1\nB_2=two words\n"), Ok(m(&[("A", "1"), ("B_2", "two words")])));
    // Blank lines and comments are skipped.
    assert_eq!(parse_env("\n  # note\nA=1\n\n#B=2"), Ok(m(&[("A", "1")])));
    // The value is everything after the first `=`, and may be empty.
    assert_eq!(parse_env("URL=http://x?a=b\nEMPTY="), Ok(m(&[("URL", "http://x?a=b"), ("EMPTY", "")])));
    // The last of a repeated key wins.
    assert_eq!(parse_env("A=1\nA=2"), Ok(m(&[("A", "2")])));
    assert_eq!(parse_env(""), Ok(m(&[])));
    // Mistakes name their line.
    assert!(parse_env("A=1\n1A=2").unwrap_err().starts_with("line 2: bad name"));
    assert!(parse_env("=x").unwrap_err().starts_with("line 1: bad name"));
    assert!(parse_env("A B=x").unwrap_err().starts_with("line 1: bad name"));
    assert_eq!(parse_env("\nJUSTAKEY").unwrap_err(), "line 2: expected KEY=VALUE");
    // What is shown reads back the same.
    let env = m(&[("B", "x=y"), ("A", "")]);
    assert_eq!(env_text(&env), "A=\nB=x=y");
    assert_eq!(parse_env(&env_text(&env)), Ok(env));
}

#[test]
fn project_env_defaults_empty_is_replaced_and_skipped_when_empty() {
    let old = json!({"projects": [{"id": "p", "name": "p"}]});
    let mut d = WsDoc::from_value(&old).unwrap();
    assert!(d.projects[0].env.is_empty());
    assert!(serde_json::to_value(&d).unwrap()["projects"][0].get("env").is_none());

    let env = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (s(k), s(v))).collect::<BTreeMap<_, _>>();
    ok(&mut d, WsOp::SetProjectEnv { id: s("p"), env: env(&[("A", "1"), ("B", "2")]) });
    assert_eq!(d.projects[0].env, env(&[("A", "1"), ("B", "2")]));
    assert_eq!(serde_json::to_value(&d).unwrap()["projects"][0]["env"]["A"], "1");
    ok(&mut d, WsOp::SetProjectEnv { id: s("p"), env: env(&[("C", "3")]) });
    assert_eq!(d.projects[0].env, env(&[("C", "3")]));
    assert!(err(&mut d, WsOp::SetProjectEnv { id: s("zz"), env: env(&[]) }).contains("no project"));
    ok(&mut d, WsOp::SetProjectEnv { id: s("p"), env: env(&[]) });
    assert!(serde_json::to_value(&d).unwrap()["projects"][0].get("env").is_none());
}

fn add_project(doc: &mut WsDoc, id: &str, name: &str) {
    ok(doc, WsOp::AddProject { id: s(id), name: s(name), root: s("/r") });
}

/// Workspace `id` with tab `<id>-t` and pane `<id>-p`.
fn add_ws(doc: &mut WsDoc, project: &str, id: &str, name: &str) {
    ok(
        doc,
        WsOp::AddWorkspace {
            project: s(project),
            id: s(id),
            name: s(name),
            folder: s("/r/f"),
            tab_id: format!("{id}-t"),
            pane_id: format!("{id}-p"),
        },
    );
}

fn base() -> WsDoc {
    let mut d = WsDoc::default();
    add_project(&mut d, "p1", "shosha");
    add_ws(&mut d, "p1", "w1", "frontend");
    d
}

fn split_op(pane: &str, dir: Dir, new_id: &str) -> WsOp {
    WsOp::SplitPane { pane: s(pane), dir, new_id: s(new_id) }
}

fn pane_ids(d: &WsDoc, tab: &str) -> Vec<String> {
    d.tab(tab).unwrap().1.layout.panes().iter().map(|p| p.id.clone()).collect()
}

fn err(d: &mut WsDoc, op: WsOp) -> String {
    let before = d.clone();
    let e = apply(d, &op).expect_err("should fail");
    assert_eq!(*d, before, "a refused op changes nothing");
    e
}

fn names(d: &WsDoc) -> Vec<&str> {
    d.projects.iter().map(|p| p.name.as_str()).collect()
}

#[test]
fn new_workspace_has_one_tab_with_one_shell() {
    let d = base();
    let (p, w) = d.workspace("w1").unwrap();
    assert_eq!(p.name, "shosha");
    assert_eq!(w.folder, "/r/f");
    assert_eq!(w.tabs.len(), 1);
    assert_eq!(w.tabs[0].name, "shell");
    assert_eq!(w.tabs[0].focus, "w1-p");
    assert_eq!(w.tabs[0].layout, Layout::Pane(Pane::shell("w1-p")));
    assert_eq!(w.active_tab, 0);
}

#[test]
fn project_ops() {
    let mut d = WsDoc::default();
    add_project(&mut d, "a", "one");
    add_project(&mut d, "b", "two");
    add_project(&mut d, "c", "three");
    ok(&mut d, WsOp::RenameProject { id: s("b"), name: s("  deux ") });
    assert_eq!(names(&d), ["one", "deux", "three"]);
    ok(&mut d, WsOp::RenameProject { id: s("b"), name: s("deux") });
    ok(&mut d, WsOp::SetCollapsed { id: s("a"), collapsed: true });
    assert!(d.project("a").unwrap().collapsed);
    ok(&mut d, WsOp::MoveProject { id: s("c"), dir: Move::Up });
    assert_eq!(names(&d), ["one", "three", "deux"]);
    ok(&mut d, WsOp::MoveProject { id: s("a"), dir: Move::Down });
    assert_eq!(names(&d), ["three", "one", "deux"]);
    ok(&mut d, WsOp::DeleteProject { id: s("b") });
    assert_eq!(names(&d), ["three", "one"]);
}

#[test]
fn project_moves_at_the_ends_do_nothing() {
    let mut d = WsDoc::default();
    add_project(&mut d, "a", "one");
    add_project(&mut d, "b", "two");
    ok(&mut d, WsOp::MoveProject { id: s("a"), dir: Move::Up });
    ok(&mut d, WsOp::MoveProject { id: s("b"), dir: Move::Down });
    assert_eq!(names(&d), ["one", "two"]);
    // A single project can't move either way.
    let mut d = WsDoc::default();
    add_project(&mut d, "a", "one");
    ok(&mut d, WsOp::MoveProject { id: s("a"), dir: Move::Up });
    ok(&mut d, WsOp::MoveProject { id: s("a"), dir: Move::Down });
}

#[test]
fn project_validation() {
    let mut d = base();
    assert!(err(&mut d, WsOp::AddProject { id: s("x"), name: s("   "), root: s("/") }).contains("empty"));
    assert!(
        err(&mut d, WsOp::AddProject { id: s("x"), name: s(" shosha "), root: s("/") })
            .contains("already exists")
    );
    assert!(err(&mut d, WsOp::AddProject { id: s("p1"), name: s("new"), root: s("/") }).contains("already used"));
    assert!(err(&mut d, WsOp::AddProject { id: s("w1-p"), name: s("new"), root: s("/") }).contains("already used"));
    add_project(&mut d, "p2", "hiero");
    assert!(err(&mut d, WsOp::RenameProject { id: s("p2"), name: s("shosha") }).contains("already exists"));
    assert!(err(&mut d, WsOp::RenameProject { id: s("p2"), name: s("") }).contains("empty"));
    assert!(err(&mut d, WsOp::RenameProject { id: s("zz"), name: s("q") }).contains("no project"));
    assert!(err(&mut d, WsOp::DeleteProject { id: s("zz") }).contains("no project"));
    assert!(err(&mut d, WsOp::SetCollapsed { id: s("zz"), collapsed: true }).contains("no project"));
}

#[test]
fn deleting_a_project_removes_everything_under_it() {
    let mut d = base();
    ok(&mut d, WsOp::DeleteProject { id: s("p1") });
    assert!(d.workspace("w1").is_none() && d.pane("w1-p").is_none() && d.tab("w1-t").is_none());
    // The ids are free again.
    add_project(&mut d, "p1", "shosha");
}

#[test]
fn workspace_ops_and_order() {
    let mut d = base();
    add_ws(&mut d, "p1", "w2", "backend");
    add_ws(&mut d, "p1", "w3", "runner");
    let order = |d: &WsDoc| -> Vec<String> {
        d.project("p1").unwrap().workspaces.iter().map(|w| w.name.clone()).collect()
    };
    assert_eq!(order(&d), ["frontend", "backend", "runner"]);
    ok(&mut d, WsOp::MoveWorkspace { id: s("w3"), dir: Move::Up });
    assert_eq!(order(&d), ["frontend", "runner", "backend"]);
    ok(&mut d, WsOp::MoveWorkspace { id: s("w1"), dir: Move::Up });
    ok(&mut d, WsOp::MoveWorkspace { id: s("w2"), dir: Move::Down });
    assert_eq!(order(&d), ["frontend", "runner", "backend"]);
    ok(&mut d, WsOp::RenameWorkspace { id: s("w2"), name: s(" api ") });
    assert_eq!(d.workspace("w2").unwrap().1.name, "api");
    ok(&mut d, WsOp::DeleteWorkspace { id: s("w3") });
    assert_eq!(order(&d), ["frontend", "api"]);
    assert!(d.pane("w3-p").is_none());
}

#[test]
fn workspaces_move_only_inside_their_project() {
    let mut d = base();
    add_project(&mut d, "p2", "hiero");
    add_ws(&mut d, "p2", "w9", "workspace a");
    ok(&mut d, WsOp::MoveWorkspace { id: s("w1"), dir: Move::Down });
    ok(&mut d, WsOp::MoveWorkspace { id: s("w9"), dir: Move::Up });
    assert_eq!(d.project("p1").unwrap().workspaces.len(), 1);
    assert_eq!(d.project("p2").unwrap().workspaces.len(), 1);
}

#[test]
fn workspace_validation() {
    let mut d = base();
    let add = |name: &str, id: &str, t: &str, p: &str| WsOp::AddWorkspace {
        project: s("p1"),
        id: s(id),
        name: s(name),
        folder: s("/"),
        tab_id: s(t),
        pane_id: s(p),
    };
    assert!(err(&mut d, add("", "w2", "t2", "q2")).contains("empty"));
    assert!(err(&mut d, add("frontend", "w2", "t2", "q2")).contains("already has a workspace"));
    assert!(err(&mut d, add("x", "w1", "t2", "q2")).contains("already used"));
    assert!(err(&mut d, add("x", "w2", "w1-t", "q2")).contains("already used"));
    assert!(err(&mut d, add("x", "w2", "t2", "w1-p")).contains("already used"));
    assert!(err(&mut d, add("x", "w2", "w2", "q2")).contains("used twice"));
    assert!(err(&mut d, add("x", "w2", "t2", "t2")).contains("used twice"));
    assert!(
        err(
            &mut d,
            WsOp::AddWorkspace {
                project: s("nope"),
                id: s("w2"),
                name: s("x"),
                folder: s("/"),
                tab_id: s("t2"),
                pane_id: s("q2")
            }
        )
        .contains("no project")
    );
    // The same name is fine in another project.
    add_project(&mut d, "p2", "hiero");
    add_ws(&mut d, "p2", "w5", "frontend");
    add_ws(&mut d, "p1", "w6", "backend");
    assert!(err(&mut d, WsOp::RenameWorkspace { id: s("w6"), name: s("frontend") }).contains("already has"));
    ok(&mut d, WsOp::RenameWorkspace { id: s("w6"), name: s("backend") });
    assert!(err(&mut d, WsOp::RenameWorkspace { id: s("w6"), name: s("  ") }).contains("empty"));
    assert!(err(&mut d, WsOp::RenameWorkspace { id: s("zz"), name: s("a") }).contains("no workspace"));
    assert!(err(&mut d, WsOp::DeleteWorkspace { id: s("zz") }).contains("no workspace"));
    assert!(err(&mut d, WsOp::MoveWorkspace { id: s("zz"), dir: Move::Up }).contains("no workspace"));
}

#[test]
fn tab_ops() {
    let mut d = base();
    let add = |id: &str, name: &str, pane: &str| WsOp::AddTab {
        workspace: s("w1"),
        id: s(id),
        name: s(name),
        pane_id: s(pane),
    };
    ok(&mut d, add("t2", "nvim", "q2"));
    ok(&mut d, add("t3", "claude", "q3"));
    let w = d.workspace("w1").unwrap().1;
    assert_eq!(w.tabs.len(), 3);
    assert_eq!(w.active_tab, 2, "a new tab is shown");
    ok(&mut d, WsOp::SetActiveTab { workspace: s("w1"), index: 0 });
    ok(&mut d, WsOp::RenameTab { id: s("t2"), name: s(" editor ") });
    assert_eq!(d.tab("t2").unwrap().1.name, "editor");
    ok(&mut d, WsOp::RenameTab { id: s("t2"), name: s("editor") });

    // Closing a tab before the active one keeps the same tab active.
    ok(&mut d, WsOp::SetActiveTab { workspace: s("w1"), index: 2 });
    ok(&mut d, WsOp::CloseTab { id: s("w1-t") });
    assert_eq!(d.workspace("w1").unwrap().1.active_tab, 1);
    assert_eq!(d.workspace("w1").unwrap().1.tabs[1].id, "t3");
    // Closing the active last tab moves to the new last one.
    ok(&mut d, WsOp::CloseTab { id: s("t3") });
    assert_eq!(d.workspace("w1").unwrap().1.active_tab, 0);
    assert_eq!(d.workspace("w1").unwrap().1.tabs.len(), 1);
}

#[test]
fn closing_the_active_middle_tab_keeps_the_index() {
    let mut d = base();
    for (t, q) in [("t2", "q2"), ("t3", "q3")] {
        ok(&mut d, WsOp::AddTab { workspace: s("w1"), id: s(t), name: s(t), pane_id: s(q) });
    }
    ok(&mut d, WsOp::SetActiveTab { workspace: s("w1"), index: 1 });
    ok(&mut d, WsOp::CloseTab { id: s("t2") });
    let w = d.workspace("w1").unwrap().1;
    assert_eq!(w.tabs[w.active_tab].id, "t3");
}

#[test]
fn tab_validation() {
    let mut d = base();
    let add = |id: &str, name: &str, pane: &str| WsOp::AddTab {
        workspace: s("w1"),
        id: s(id),
        name: s(name),
        pane_id: s(pane),
    };
    assert!(err(&mut d, add("t2", " ", "q2")).contains("empty"));
    assert!(err(&mut d, add("t2", "shell", "q2")).contains("already has a tab"));
    assert!(err(&mut d, add("w1", "x", "q2")).contains("already used"));
    assert!(err(&mut d, add("t2", "x", "w1-p")).contains("already used"));
    assert!(err(&mut d, add("t2", "x", "t2")).contains("used twice"));
    assert!(
        err(&mut d, WsOp::AddTab { workspace: s("zz"), id: s("t2"), name: s("x"), pane_id: s("q2") })
            .contains("no workspace")
    );
    ok(&mut d, add("t2", "other", "q2"));
    assert!(err(&mut d, WsOp::RenameTab { id: s("t2"), name: s("shell") }).contains("already has a tab"));
    assert!(err(&mut d, WsOp::RenameTab { id: s("t2"), name: s("") }).contains("empty"));
    assert!(err(&mut d, WsOp::RenameTab { id: s("zz"), name: s("a") }).contains("no tab"));
    assert!(err(&mut d, WsOp::SetActiveTab { workspace: s("w1"), index: 2 }).contains("doesn't exist"));
    assert!(err(&mut d, WsOp::SetActiveTab { workspace: s("zz"), index: 0 }).contains("no workspace"));
    assert!(err(&mut d, WsOp::CloseTab { id: s("zz") }).contains("no tab"));
}

#[test]
fn the_last_tab_cannot_be_closed() {
    let mut d = base();
    assert!(err(&mut d, WsOp::CloseTab { id: s("w1-t") }).contains("last tab"));
    // Neither by closing its last pane.
    assert!(err(&mut d, WsOp::ClosePane { pane: s("w1-p") }).contains("last tab"));
    assert_eq!(d.workspace("w1").unwrap().1.tabs.len(), 1);
}

#[test]
fn split_replaces_a_pane_with_two() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    let tab = d.tab("w1-t").unwrap().1;
    match &tab.layout {
        Layout::Split { dir, children, sizes } => {
            assert_eq!(*dir, Dir::Horizontal);
            assert_eq!(children.len(), 2);
            assert_eq!(sizes, &[1, 1]);
        }
        _ => panic!("expected a split"),
    }
    assert_eq!(pane_ids(&d, "w1-t"), ["w1-p", "b"]);
    assert_eq!(tab.focus, "b", "the new pane gets the focus");
}

#[test]
fn split_in_the_parents_direction_adds_a_sibling() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Horizontal, "c"));
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "d"));
    let Layout::Split { children, sizes, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(children.len(), 4, "no nesting");
    assert!(children.iter().all(|c| matches!(c, Layout::Pane(_))));
    assert_eq!(pane_ids(&d, "w1-t"), ["w1-p", "d", "b", "c"]);
    assert_eq!(sizes.len(), 4);
    assert!(sizes.iter().all(|&x| x >= 1));
}

#[test]
fn split_in_the_other_direction_nests() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Vertical, "c"));
    let Layout::Split { children, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(children.len(), 2);
    let Layout::Split { dir, children: inner, .. } = &children[1] else { panic!("nested split") };
    assert_eq!(*dir, Dir::Vertical);
    assert_eq!(inner.len(), 2);
    assert_eq!(pane_ids(&d, "w1-t"), ["w1-p", "b", "c"]);
    // Splitting the nested one again, the same way, adds a sibling there.
    ok(&mut d, split_op("c", Dir::Vertical, "e"));
    assert_eq!(pane_ids(&d, "w1-t"), ["w1-p", "b", "c", "e"]);
}

#[test]
fn split_halves_the_weight_and_inherits_the_folder() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    let Layout::Split { sizes, .. } = &mut d.projects[0].workspaces[0].tabs[0].layout else { panic!() };
    sizes[0] = 7;
    sizes[1] = 3;
    if let Some((_, _, _)) = d.pane("b") {
        let p = d.projects[0].workspaces[0].tabs[0].layout.find_mut("b").unwrap();
        p.cwd = Some(s("/elsewhere"));
    }
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "c"));
    ok(&mut d, split_op("b", Dir::Horizontal, "e"));
    let Layout::Split { sizes, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    // 7 -> 4 + 3, then 3 -> 2 + 1.
    assert_eq!(sizes, &[4, 3, 2, 1]);
    assert_eq!(d.pane("e").unwrap().2.cwd.as_deref(), Some("/elsewhere"));
    assert_eq!(d.pane("c").unwrap().2.command, None);
}

#[test]
fn split_validation() {
    let mut d = base();
    assert!(err(&mut d, split_op("zz", Dir::Vertical, "b")).contains("no pane"));
    assert!(err(&mut d, split_op("w1-p", Dir::Vertical, "w1-p")).contains("already used"));
    assert!(err(&mut d, split_op("w1-p", Dir::Vertical, "")).contains("empty"));
}

#[test]
fn closing_a_pane_collapses_the_split() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, WsOp::ClosePane { pane: s("b") });
    assert_eq!(d.tab("w1-t").unwrap().1.layout, Layout::Pane(Pane::shell("w1-p")));
    assert_eq!(d.tab("w1-t").unwrap().1.focus, "w1-p");
}

#[test]
fn closing_in_a_nested_split_merges_levels() {
    let mut d = base();
    // [a | [b / c]]; closing b leaves [a | c].
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Vertical, "c"));
    ok(&mut d, WsOp::ClosePane { pane: s("b") });
    let Layout::Split { dir, children, sizes } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(*dir, Dir::Horizontal);
    assert_eq!(children.len(), 2);
    assert_eq!(sizes.len(), 2);
    assert!(children.iter().all(|c| matches!(c, Layout::Pane(_))));
    assert_eq!(pane_ids(&d, "w1-t"), ["w1-p", "c"]);
}

#[test]
fn collapsing_a_split_merges_equal_directions_upward() {
    let mut d = base();
    // H[a, V[H[b, c], x]]: closing x makes V a single child H[b, c], which joins the outer H.
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "x0"));
    ok(&mut d, split_op("x0", Dir::Vertical, "x"));
    ok(&mut d, split_op("x0", Dir::Horizontal, "c"));
    ok(&mut d, WsOp::ClosePane { pane: s("x") });
    let Layout::Split { dir, children, sizes } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(*dir, Dir::Horizontal);
    assert_eq!(children.len(), 3, "flattened: {children:?}");
    assert!(children.iter().all(|c| matches!(c, Layout::Pane(_))));
    assert_eq!(sizes.len(), 3);
    assert_eq!(pane_ids(&d, "w1-t"), ["w1-p", "x0", "c"]);
}

#[test]
fn closing_moves_the_focus_to_the_neighbour() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Horizontal, "c"));
    // order: w1-p b c; focus is c (the newest).
    ok(&mut d, WsOp::SetFocus { pane: s("b") });
    ok(&mut d, WsOp::ClosePane { pane: s("b") });
    assert_eq!(d.tab("w1-t").unwrap().1.focus, "c");
    ok(&mut d, WsOp::ClosePane { pane: s("c") });
    assert_eq!(d.tab("w1-t").unwrap().1.focus, "w1-p");
    // Closing a pane that isn't focused leaves the focus alone.
    ok(&mut d, split_op("w1-p", Dir::Vertical, "e"));
    ok(&mut d, WsOp::SetFocus { pane: s("w1-p") });
    ok(&mut d, WsOp::ClosePane { pane: s("e") });
    assert_eq!(d.tab("w1-t").unwrap().1.focus, "w1-p");
}

#[test]
fn closing_the_last_pane_of_a_tab_closes_the_tab() {
    let mut d = base();
    ok(&mut d, WsOp::AddTab { workspace: s("w1"), id: s("t2"), name: s("nvim"), pane_id: s("q2") });
    ok(&mut d, WsOp::ClosePane { pane: s("q2") });
    let w = d.workspace("w1").unwrap().1;
    assert_eq!(w.tabs.len(), 1);
    assert_eq!(w.tabs[0].id, "w1-t");
    assert_eq!(w.active_tab, 0);
    assert!(d.pane("q2").is_none());
}

#[test]
fn close_pane_validation() {
    let mut d = base();
    assert!(err(&mut d, WsOp::ClosePane { pane: s("zz") }).contains("no pane"));
    assert!(err(&mut d, WsOp::SetFocus { pane: s("zz") }).contains("no pane"));
    assert!(err(&mut d, WsOp::SetTerminal { pane: s("zz"), terminal: None }).contains("no pane"));
    assert!(err(&mut d, WsOp::SetCommand { pane: s("zz"), command: None }).contains("no pane"));
}

#[test]
fn rename_pane() {
    let mut d = WsDoc::default();
    ok(&mut d, WsOp::AddProject { id: s("p"), name: s("p"), root: s("/r") });
    ok(&mut d, WsOp::AddWorkspace { project: s("p"), id: s("w"), name: s("w"), folder: s("/r"), tab_id: s("t"), pane_id: s("n") });
    ok(&mut d, WsOp::RenamePane { pane: s("n"), name: Some(s("  api server ")) });
    assert_eq!(d.pane("n").unwrap().2.name.as_deref(), Some("api server"));
    // Blank or None clears it.
    ok(&mut d, WsOp::RenamePane { pane: s("n"), name: Some(s("  ")) });
    assert_eq!(d.pane("n").unwrap().2.name, None);
    ok(&mut d, WsOp::RenamePane { pane: s("n"), name: Some(s("x")) });
    ok(&mut d, WsOp::RenamePane { pane: s("n"), name: None });
    assert_eq!(d.pane("n").unwrap().2.name, None);
    assert!(err(&mut d, WsOp::RenamePane { pane: s("zz"), name: None }).contains("no pane"));
    // Names round-trip and are left out of the JSON when unset.
    ok(&mut d, WsOp::RenamePane { pane: s("n"), name: Some(s("api")) });
    let v = serde_json::to_value(&d).unwrap();
    assert!(v.to_string().contains("\"name\":\"api\""));
    let back: WsDoc = serde_json::from_value(v).unwrap();
    assert_eq!(back.pane("n").unwrap().2.name.as_deref(), Some("api"));
}

/// A live shell (pid 1) at its prompt in `cwd`; `None`: nothing reported yet.
fn live_in(addr: &str, cwd: Option<&str>) -> hc_client::Terminal {
    let fg = cwd.map(|c| json!({ "pid": 1, "name": "zsh", "cwd": c }));
    serde_json::from_value(json!({ "address": addr, "state": "live", "pid": 1, "cwd": "/r/f", "foreground": fg })).unwrap()
}

#[test]
fn cwd_is_the_shells_not_a_program_in_front_and_never_for_command_panes() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, WsOp::SetTerminal { pane: s("w1-p"), terminal: Some(s("t1")) });
    ok(&mut d, WsOp::SetTerminal { pane: s("b"), terminal: Some(s("t2")) });
    ok(&mut d, WsOp::SetCommand { pane: s("b"), command: Some(s("nvim .")) });
    // nvim (pid 7) runs in front of the shell and has :cd'd elsewhere.
    let mut in_front = live_in("t1", None);
    in_front.foreground = Some(hc_client::Foreground { pid: 7, name: "nvim".into(), argv: vec![], cwd: "/r/f/deep".into() });
    let mut set = TerminalSet::new();
    set.reset(1, vec![in_front, live_in("t2", Some("/r/f/sub"))]);
    assert!(cwd_ops(&d, &set).is_empty());
}

#[test]
fn cwd_follows_the_live_program_and_falls_back_to_the_folder() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("w1-p", Dir::Vertical, "c"));
    ok(&mut d, WsOp::SetTerminal { pane: s("w1-p"), terminal: Some(s("t1")) });
    ok(&mut d, WsOp::SetTerminal { pane: s("b"), terminal: Some(s("t2")) });
    ok(&mut d, WsOp::SetTerminal { pane: s("c"), terminal: Some(s("m/t3")) });
    let mut set = TerminalSet::new();
    set.reset(1, vec![live_in("t1", Some("/r/f/src")), live_in("t2", Some("/r/f")), live_in("m/t3", Some("/far"))]);
    // t2 sits in the folder (nothing to record), m/t3 is remote.
    let ops = cwd_ops(&d, &set);
    assert_eq!(ops, vec![WsOp::SetCwd { pane: s("w1-p"), cwd: Some(s("/r/f/src")) }]);
    for op in &ops {
        ok(&mut d, op.clone());
    }
    assert_eq!(d.pane("w1-p").unwrap().2.cwd.as_deref(), Some("/r/f/src"));
    assert!(cwd_ops(&d, &set).is_empty(), "already recorded");
    // Back in the folder: back to None. No foreground yet: left alone.
    set.reset(2, vec![live_in("t1", Some("/r/f")), live_in("t2", None)]);
    assert_eq!(cwd_ops(&d, &set), vec![WsOp::SetCwd { pane: s("w1-p"), cwd: None }]);
    // A pane that is gone is skipped, not an error; hidden panes count.
    ok(&mut d, WsOp::SetCwd { pane: s("zz"), cwd: Some(s("/x")) });
    ok(&mut d, WsOp::HideOthers { pane: s("c") });
    ok(&mut d, WsOp::SetCwd { pane: s("b"), cwd: Some(s("/x")) });
    let hidden = &d.tab("w1-t").unwrap().1.hidden;
    assert_eq!(hidden.iter().find(|p| p.id == "b").and_then(|p| p.cwd.as_deref()), Some("/x"));
}

#[test]
fn focus_command_and_terminal() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, WsOp::SetFocus { pane: s("w1-p") });
    assert_eq!(d.tab("w1-t").unwrap().1.focus, "w1-p");
    ok(&mut d, WsOp::SetCommand { pane: s("b"), command: Some(s("nvim .")) });
    ok(&mut d, WsOp::SetTerminal { pane: s("b"), terminal: Some(s("t7")) });
    let p = d.pane("b").unwrap().2;
    assert_eq!(p.command.as_deref(), Some("nvim ."));
    assert_eq!(p.terminal.as_deref(), Some("t7"));
    ok(&mut d, WsOp::SetTerminal { pane: s("b"), terminal: None });
    assert_eq!(d.pane("b").unwrap().2.terminal, None);
}

#[test]
fn panes_of_a_workspace_span_all_tabs() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, WsOp::AddTab { workspace: s("w1"), id: s("t2"), name: s("x"), pane_id: s("q2") });
    let ids: Vec<_> = d.workspace("w1").unwrap().1.panes().iter().map(|p| p.id.clone()).collect();
    assert_eq!(ids, ["w1-p", "b", "q2"]);
    assert_eq!(d.pane("q2").unwrap().0.id, "w1");
    assert_eq!(d.pane("q2").unwrap().1.id, "t2");
}

fn area(w: u16, h: u16) -> Rect {
    Rect::new(0, 0, w, h)
}

fn pane(id: &str) -> Layout {
    Layout::Pane(Pane::shell(id))
}

/// Every cell of `area` is covered by exactly one rect.
fn assert_exact_cover(got: &[(String, Rect)], area: Rect) {
    let mut grid = vec![0u8; area.width as usize * area.height as usize];
    for (id, r) in got {
        for y in r.y..r.y + r.height {
            for x in r.x..r.x + r.width {
                assert!(
                    x >= area.x && x < area.x + area.width && y >= area.y && y < area.y + area.height,
                    "{id} outside the area"
                );
                grid[(y - area.y) as usize * area.width as usize + (x - area.x) as usize] += 1;
            }
        }
    }
    assert!(grid.iter().all(|&c| c == 1), "every cell exactly once");
}

#[test]
fn rects_single_pane_fills_the_area() {
    let a = Rect::new(3, 2, 40, 10);
    assert_eq!(rects(&pane("a"), a), vec![(s("a"), a)]);
}

#[test]
fn rects_follow_the_weights() {
    let l = Layout::Split { dir: Dir::Horizontal, children: vec![pane("a"), pane("b")], sizes: vec![1, 3] };
    let r = rects(&l, area(80, 24));
    assert_eq!(r, vec![(s("a"), Rect::new(0, 0, 20, 24)), (s("b"), Rect::new(20, 0, 60, 24))]);
    let l = Layout::Split { dir: Dir::Vertical, children: vec![pane("a"), pane("b")], sizes: vec![1, 1] };
    let r = rects(&l, Rect::new(5, 5, 10, 9));
    assert_eq!(r[0].1, Rect::new(5, 5, 10, 4));
    assert_eq!(r[1].1, Rect::new(5, 9, 10, 5));
    assert_exact_cover(&r, Rect::new(5, 5, 10, 9));
}

#[test]
fn rects_odd_sizes_lose_no_cells() {
    for w in [1u16, 2, 3, 7, 80, 101, 237] {
        for weights in [vec![1, 1, 1], vec![2, 3, 5], vec![1, 100, 1], vec![0, 0, 0], vec![1]] {
            let l = Layout::Split {
                dir: Dir::Horizontal,
                children: vec![pane("a"), pane("b"), pane("c")],
                sizes: weights,
            };
            let a = Rect::new(2, 1, w, 5);
            let r = rects(&l, a);
            assert_eq!(r.len(), 3);
            assert_exact_cover(&r, a);
        }
    }
}

#[test]
fn rects_missing_weights_count_as_one() {
    let l = Layout::Split { dir: Dir::Horizontal, children: vec![pane("a"), pane("b")], sizes: vec![] };
    let r = rects(&l, area(11, 3));
    assert_eq!(r[0].1.width + r[1].1.width, 11);
    assert_eq!(r[0].1.width, 5);
}

#[test]
fn borders_sit_between_neighbours_and_nest() {
    let inner = Layout::Split { dir: Dir::Vertical, children: vec![pane("b"), pane("c")], sizes: vec![1, 2] };
    let l = Layout::Split { dir: Dir::Horizontal, children: vec![pane("a"), inner, pane("d")], sizes: vec![1, 1, 1] };
    let a = Rect::new(0, 0, 90, 30);
    let bs = borders(&l, a);
    assert_eq!(bs.len(), 3);
    assert_eq!((bs[0].path.clone(), bs[0].index, bs[0].at, bs[0].dir), (vec![], 0, 30, Dir::Horizontal));
    assert_eq!((bs[1].path.clone(), bs[1].index, bs[1].at), (vec![], 1, 60));
    assert_eq!((bs[2].path.clone(), bs[2].index, bs[2].at, bs[2].dir), (vec![1], 0, 10, Dir::Vertical));
    // Two cells, along the whole length of the split only.
    assert!(bs[0].contains(29, 0) && bs[0].contains(30, 29));
    assert!(!bs[0].contains(28, 5) && !bs[0].contains(31, 5) && !bs[0].contains(30, 30));
    assert!(bs[2].contains(45, 9) && bs[2].contains(45, 10));
    assert!(!bs[2].contains(29, 10), "outside the inner split");
    assert!(borders(&pane("a"), a).is_empty());
}

#[test]
fn drag_sizes_follow_the_pointer_and_keep_five_percent() {
    let l = Layout::Split { dir: Dir::Horizontal, children: vec![pane("a"), pane("b"), pane("c")], sizes: vec![1, 1, 1] };
    let a = Rect::new(10, 0, 90, 30);
    let b = borders(&l, a)[0].clone(); // between a and b: at = 40
    assert_eq!(drag_sizes(&l, &b, 50), Some(vec![40, 20, 30]), "c keeps its cells");
    assert_eq!(drag_sizes(&l, &b, 40), Some(vec![30, 30, 30]));
    // Never closer than 5% (5 cells of 90, rounded up) to the neighbours' far edges.
    assert_eq!(drag_sizes(&l, &b, 0), Some(vec![5, 55, 30]));
    assert_eq!(drag_sizes(&l, &b, 500), Some(vec![55, 5, 30]));
    let b2 = borders(&l, a)[1].clone();
    assert_eq!(drag_sizes(&l, &b2, 500), Some(vec![30, 55, 5]));
    // Vertical splits use rows.
    let v = Layout::Split { dir: Dir::Vertical, children: vec![pane("a"), pane("b")], sizes: vec![] };
    let vb = borders(&v, Rect::new(0, 2, 40, 20))[0].clone();
    assert_eq!(drag_sizes(&v, &vb, 7), Some(vec![5, 15]));
    // A split that is not there (the layout changed under the drag).
    assert_eq!(drag_sizes(&pane("a"), &b, 50), None);
}

#[test]
fn set_sizes_sets_one_split() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Vertical, "c"));
    let tab = s("w1-t");
    let op = |path: Vec<usize>, sizes: Vec<u16>| WsOp::SetSizes { tab: tab.clone(), path, sizes };
    ok(&mut d, op(vec![], vec![30, 70]));
    ok(&mut d, op(vec![1], vec![1, 3]));
    let Layout::Split { sizes, children, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(sizes, &vec![30, 70]);
    let Layout::Split { sizes: inner, .. } = &children[1] else { panic!() };
    assert_eq!(inner, &vec![1, 3]);
    assert_eq!(widths(&d, "w1-t")[0], ("w1-p".to_string(), 30, 40));
    // Refused: wrong count, zero weight, not a split, no such path or tab.
    assert!(err(&mut d, op(vec![], vec![1, 2, 3])).contains("2 children"));
    assert!(err(&mut d, op(vec![], vec![0, 5])).contains("no share"));
    assert!(err(&mut d, op(vec![0], vec![1])).contains("no split"));
    assert!(err(&mut d, op(vec![7], vec![1])).contains("no split"));
    assert!(err(&mut d, WsOp::SetSizes { tab: s("nope"), path: vec![], sizes: vec![1, 1] }).contains("no tab"));
    // Nothing changed by the refusals.
    let Layout::Split { sizes, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(sizes, &vec![30, 70]);
}

#[test]
fn rects_nested() {
    let inner = Layout::Split { dir: Dir::Vertical, children: vec![pane("b"), pane("c")], sizes: vec![1, 2] };
    let l = Layout::Split { dir: Dir::Horizontal, children: vec![pane("a"), inner], sizes: vec![1, 1] };
    let a = Rect::new(0, 0, 81, 31);
    let r = rects(&l, a);
    assert_eq!(r.iter().map(|(i, _)| i.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
    assert_eq!(r[0].1, Rect::new(0, 0, 40, 31));
    assert_eq!(r[1].1, Rect::new(40, 0, 41, 10));
    assert_eq!(r[2].1, Rect::new(40, 10, 41, 21));
    assert_exact_cover(&r, a);
}

fn do_resize(d: &mut WsDoc, pane: &str, dir: Dir, delta: i16) {
    let tab = d.pane(pane).unwrap().1.id.clone();
    ok(d, WsOp::ResizePane { tab, pane: s(pane), dir, delta });
}

fn widths(d: &WsDoc, tab: &str) -> Vec<(String, u16, u16)> {
    let l = &d.tab(tab).unwrap().1.layout;
    rects(l, Rect::new(0, 0, 100, 40)).into_iter().map(|(id, r)| (id, r.width, r.height)).collect()
}

#[test]
fn resize_grows_one_side_and_shrinks_its_neighbour() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    let before = widths(&d, "w1-t");
    assert_eq!(before, [(s("w1-p"), 50, 40), (s("b"), 50, 40)]);
    do_resize(&mut d, "w1-p", Dir::Horizontal, 10);
    let w = widths(&d, "w1-t");
    assert!(w[0].1 > 50 && w[1].1 < 50 && w[0].1 + w[1].1 == 100, "{w:?}");
    // Shrinking the last pane gives the room to the previous one.
    do_resize(&mut d, "b", Dir::Horizontal, -10);
    let w2 = widths(&d, "w1-t");
    assert!(w2[1].1 < w[1].1, "{w2:?}");
    // The other axis has no split here: nothing changes.
    let snapshot = d.clone();
    do_resize(&mut d, "b", Dir::Vertical, 10);
    assert_eq!(d, snapshot);
}

#[test]
fn resize_picks_the_nearest_split_of_that_direction() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Vertical, "c"));
    // a | (b over c). Vertical from b moves the inner border only.
    do_resize(&mut d, "b", Dir::Vertical, 10);
    let w = widths(&d, "w1-t");
    assert_eq!(w[0], (s("w1-p"), 50, 40));
    assert!(w[1].2 > 20 && w[2].2 < 20, "{w:?}");
    // Horizontal from b goes past the inner split to the outer one.
    do_resize(&mut d, "b", Dir::Horizontal, 10);
    let w = widths(&d, "w1-t");
    assert!(w[0].1 < 50 || w[1].1 > 50, "{w:?}");
    assert_eq!(w[1].1, w[2].1);
    // ...and from the left pane the same outer split grows it.
    do_resize(&mut d, "w1-p", Dir::Horizontal, 20);
    assert!(widths(&d, "w1-t")[0].1 > w[0].1);
}

#[test]
fn resize_weights_never_drop_below_one_and_stop_at_the_limit() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Horizontal, "c"));
    for _ in 0..60 {
        do_resize(&mut d, "w1-p", Dir::Horizontal, 7);
    }
    let Layout::Split { sizes, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert!(sizes.iter().all(|&x| x >= 1), "{sizes:?}");
    assert_eq!(sizes.len(), 3);
    // The next pane gave all it could; asking for more is a no-op.
    let snapshot = d.clone();
    do_resize(&mut d, "w1-p", Dir::Horizontal, 7);
    assert_eq!(d, snapshot);
    // Shrinking to the floor stops too.
    for _ in 0..60 {
        do_resize(&mut d, "w1-p", Dir::Horizontal, -7);
    }
    let Layout::Split { sizes, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert!(sizes.iter().all(|&x| x >= 1));
    let snapshot = d.clone();
    do_resize(&mut d, "w1-p", Dir::Horizontal, -7);
    assert_eq!(d, snapshot);
    // Every pane still gets cells.
    assert!(widths(&d, "w1-t").iter().all(|w| w.1 >= 1));
}

#[test]
fn resize_checks_its_ids() {
    let mut d = base();
    add_ws(&mut d, "p1", "w2", "backend");
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    let e = err(&mut d, WsOp::ResizePane { tab: s("w2-t"), pane: s("b"), dir: Dir::Horizontal, delta: 5 });
    assert!(e.contains("not in tab"), "{e}");
    let e = err(&mut d, WsOp::ResizePane { tab: s("nope"), pane: s("b"), dir: Dir::Horizontal, delta: 5 });
    assert!(e.contains("no tab"), "{e}");
}

#[test]
fn rects_tiny_and_empty_areas_do_not_panic() {
    let l = Layout::Split { dir: Dir::Horizontal, children: vec![pane("a"), pane("b")], sizes: vec![1, 1] };
    for a in [area(0, 0), area(1, 1), area(0, 5)] {
        let r = rects(&l, a);
        assert_eq!(r.len(), 2);
        assert_exact_cover(&r, a);
    }
}

#[test]
fn rects_of_a_real_tab() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Vertical, "c"));
    ok(&mut d, split_op("c", Dir::Horizontal, "e"));
    let a = area(123, 47);
    let r = rects(&d.tab("w1-t").unwrap().1.layout, a);
    assert_eq!(r.len(), 4);
    assert_exact_cover(&r, a);
}

fn term(addr: &str, state: Option<&str>) -> hc_client::Terminal {
    let mut v = json!({"address": addr});
    if let Some(st) = state {
        v["status"] = json!({"state": st});
    }
    serde_json::from_value(v).expect("terminal json")
}

fn set_of(list: &[(&str, Option<&str>)]) -> TerminalSet {
    let mut set = TerminalSet::new();
    set.reset(1, list.iter().map(|(a, s)| term(a, *s)).collect());
    set
}

/// Workspace with panes a, b, c on terminals t1, t2, t3 (c has none).
fn status_doc() -> WsDoc {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Horizontal, "c"));
    ok(&mut d, WsOp::SetTerminal { pane: s("w1-p"), terminal: Some(s("t1")) });
    ok(&mut d, WsOp::SetTerminal { pane: s("b"), terminal: Some(s("t2")) });
    d
}

#[test]
fn status_priority() {
    let d = status_doc();
    let w = d.workspace("w1").unwrap().1;
    let st = |a: Option<&str>, b: Option<&str>| workspace_status(w, &set_of(&[("t1", a), ("t2", b)]));
    assert_eq!(st(None, None), WsStatus::None);
    assert_eq!(st(Some("idle"), None), WsStatus::Idle);
    assert_eq!(st(Some("idle"), Some("done")), WsStatus::Done);
    assert_eq!(st(Some("done"), Some("working")), WsStatus::Working);
    assert_eq!(st(Some("working"), Some("blocked")), WsStatus::Attention);
    assert_eq!(st(Some("error"), Some("working")), WsStatus::Attention);
    assert_eq!(st(Some("blocked"), Some("error")), WsStatus::Attention);
    assert!(WsStatus::Attention > WsStatus::Working && WsStatus::Working > WsStatus::Done);
    assert!(WsStatus::Done > WsStatus::Idle && WsStatus::Idle > WsStatus::None);
}

#[test]
fn status_ignores_missing_terminals() {
    let d = status_doc();
    let w = d.workspace("w1").unwrap().1;
    // t1 and t2 are not in the set (the terminals are gone).
    assert_eq!(workspace_status(w, &set_of(&[("t9", Some("blocked"))])), WsStatus::None);
    assert_eq!(workspace_status(w, &TerminalSet::new()), WsStatus::None);
    // A pane without an address counts as nothing.
    assert_eq!(pane_status(&Pane::shell("x"), &set_of(&[("t1", Some("working"))])), WsStatus::None);
}

#[test]
fn status_spans_tabs_and_projects() {
    let mut d = status_doc();
    ok(&mut d, WsOp::AddTab { workspace: s("w1"), id: s("t2x"), name: s("claude"), pane_id: s("q2") });
    ok(&mut d, WsOp::SetTerminal { pane: s("q2"), terminal: Some(s("t3")) });
    add_project(&mut d, "p2", "empty");
    let set = set_of(&[("t1", Some("idle")), ("t3", Some("blocked"))]);
    assert_eq!(workspace_status(d.workspace("w1").unwrap().1, &set), WsStatus::Attention);
    assert_eq!(project_status(d.project("p1").unwrap(), &set), WsStatus::Attention);
    assert_eq!(project_status(d.project("p2").unwrap(), &set), WsStatus::None);
}

#[test]
fn serde_round_trip_keeps_unknown_keys() {
    let mut d = WsDoc::from_value(&json!({"version": 3, "projects": [], "note": {"a": [1, 2]}})).unwrap();
    add_project(&mut d, "p1", "shosha");
    add_ws(&mut d, "p1", "w1", "frontend");
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, split_op("b", Dir::Vertical, "c"));
    ok(&mut d, WsOp::SetCommand { pane: s("c"), command: Some(s("claude")) });
    ok(&mut d, WsOp::SetTerminal { pane: s("c"), terminal: Some(s("t4")) });
    let v = serde_json::to_value(&d).unwrap();
    assert_eq!(v["version"], 3);
    assert_eq!(v["note"], json!({"a": [1, 2]}));
    assert_eq!(WsDoc::from_value(&v).unwrap(), d);
    // Through text too.
    let text = serde_json::to_string(&d).unwrap();
    assert_eq!(serde_json::from_str::<WsDoc>(&text).unwrap(), d);
}

#[test]
fn json_format() {
    let mut d = WsDoc::default();
    add_project(&mut d, "p1", "hiero");
    add_ws(&mut d, "p1", "w1", "workspace a");
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    let v = serde_json::to_value(&d).unwrap();
    let tab = &v["projects"][0]["workspaces"][0]["tabs"][0];
    assert_eq!(
        tab["layout"],
        json!({
            "type": "split",
            "dir": "horizontal",
            "children": [
                {"type": "pane", "id": "w1-p"},
                {"type": "pane", "id": "b"}
            ],
            "sizes": [1, 1]
        })
    );
    assert_eq!(tab["focus"], "b");
}

#[test]
fn reading_is_forgiving() {
    // Missing optional fields get defaults.
    let d = WsDoc::from_value(&json!({
        "projects": [{"id": "p", "name": "n", "workspaces": [{"id": "w", "name": "x", "tabs": [
            {"id": "t", "name": "shell", "layout": {"type": "pane", "id": "a"}}
        ]}]}]
    })).unwrap();
    let (_, w) = d.workspace("w").unwrap();
    assert_eq!(w.active_tab, 0);
    assert_eq!(w.folder, "");
    assert!(!d.projects[0].collapsed);
    assert_eq!(d.pane("a").unwrap().2.terminal, None);
    // Null (never written) is an empty doc.
    assert!(WsDoc::from_value(&Value::Null).unwrap().projects.is_empty());
    // Unreadable is an error, never empty: an update would write the empty doc back.
    assert!(WsDoc::from_value(&json!({"projects": "nope"})).is_err());
    // A split without sizes still works.
    let l: Layout = serde_json::from_value(json!({
        "type": "split", "dir": "vertical",
        "children": [{"type": "pane", "id": "a"}, {"type": "pane", "id": "b"}]
    }))
    .unwrap();
    assert_eq!(rects(&l, area(4, 10)).len(), 2);
}

#[test]
fn new_ids_are_distinct() {
    let ids: std::collections::HashSet<String> = (0..1000).map(|_| new_id("w")).collect();
    assert_eq!(ids.len(), 1000);
    assert!(ids.iter().all(|i| i.starts_with("w-")));
}

#[test]
fn tree_text() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    ok(&mut d, WsOp::SetCommand { pane: s("b"), command: Some(s("nvim")) });
    ok(&mut d, WsOp::SetTerminal { pane: s("b"), terminal: Some(s("t3")) });
    let t = render_tree(&d);
    assert!(t.starts_with("shosha  /r\n  frontend  /r/f\n    tab shell *\n"), "{t}");
    assert!(t.contains("split horizontal [1:1]"));
    assert!(t.contains("pane b  nvim  terminal t3 *"));
    assert!(render_tree(&WsDoc::default()).contains("no projects"));
}

#[test]
fn set_layout_puts_back_a_saved_layout_with_its_sizes() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "a"));
    ok(&mut d, WsOp::SetSizes { tab: s("w1-t"), path: vec![], sizes: vec![4, 3] });
    ok(&mut d, WsOp::RenamePane { pane: s("a"), name: Some(s("old")) });
    let saved = d.tab("w1-t").unwrap().1.layout.clone();
    // A debug pane comes and goes; the sizes don't come back by themselves.
    ok(&mut d, split_op("a", Dir::Vertical, "dbg"));
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "dbg2"));
    ok(&mut d, WsOp::RenamePane { pane: s("a"), name: Some(s("new")) });
    ok(&mut d, WsOp::ClosePane { pane: s("dbg") });
    ok(&mut d, WsOp::ClosePane { pane: s("dbg2") });
    assert_ne!(d.tab("w1-t").unwrap().1.layout, saved);
    ok(&mut d, WsOp::SetLayout { tab: s("w1-t"), layout: saved.clone() });
    let Layout::Split { sizes, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(sizes, &[4, 3]);
    // The panes keep what they have now.
    assert_eq!(d.pane("a").unwrap().2.name.as_deref(), Some("new"));
    // Not with other panes than the tab has.
    ok(&mut d, split_op("a", Dir::Vertical, "extra"));
    assert!(err(&mut d, WsOp::SetLayout { tab: s("w1-t"), layout: saved }).contains("changed"));
}

#[test]
fn set_layout_brings_back_hidden_panes() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "shell"));
    ok(&mut d, WsOp::SetTerminal { pane: s("shell"), terminal: Some(s("t9")) });
    ok(&mut d, WsOp::SetSizes { tab: s("w1-t"), path: vec![], sizes: vec![5, 3] });
    ok(&mut d, WsOp::SetFocus { pane: s("w1-p") });
    let saved = d.tab("w1-t").unwrap().1.layout.clone();
    // Hidden for a debug session: out of the tab, its terminal untouched.
    ok(&mut d, WsOp::HideOthers { pane: s("w1-p") });
    let t = d.tab("w1-t").unwrap().1;
    assert_eq!((t.layout.panes().len(), t.hidden.len(), t.hidden_by.as_deref()), (1, 1, Some("w1-p")));
    ok(&mut d, split_op("w1-p", Dir::Vertical, "dbg"));
    ok(&mut d, WsOp::ClosePane { pane: s("dbg") });
    ok(&mut d, WsOp::SetLayout { tab: s("w1-t"), layout: saved.clone() });
    let t = d.tab("w1-t").unwrap().1;
    assert_eq!(t.layout, saved);
    assert!(t.hidden.is_empty() && t.hidden_by.is_none());
    assert_eq!(d.pane("shell").unwrap().2.terminal.as_deref(), Some("t9"));
    assert_eq!(t.focus, "w1-p");
    // Not when a pane of the layout lives in another tab now.
    add_ws(&mut d, "p1", "w2", "backend");
    ok(&mut d, WsOp::ClosePane { pane: s("shell") });
    let mut other = saved.clone();
    if let Layout::Split { children, .. } = &mut other {
        children[1] = Layout::Pane(Pane::shell("w2-p"));
    }
    assert!(err(&mut d, WsOp::SetLayout { tab: s("w1-t"), layout: other }).contains("another tab"));
    // without_pane drops one and keeps the rest.
    assert_eq!(without_pane(&saved, "shell").panes().len(), 1);
}

#[test]
fn hidden_panes_come_back_when_the_pane_that_hid_them_closes() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "shell"));
    ok(&mut d, split_op("shell", Dir::Vertical, "logs"));
    ok(&mut d, WsOp::SetTerminal { pane: s("logs"), terminal: Some(s("t5")) });
    ok(&mut d, WsOp::HideOthers { pane: s("w1-p") });
    assert_eq!(pane_ids(&d, "w1-t"), vec!["w1-p"]);
    // Their ids stay taken while hidden.
    assert!(err(&mut d, split_op("w1-p", Dir::Horizontal, "logs")).contains("logs"));
    // nvim's pane closes (it was the only one on screen): the tab stays, with them.
    ok(&mut d, WsOp::ClosePane { pane: s("w1-p") });
    let t = d.tab("w1-t").unwrap().1;
    assert_eq!(pane_ids(&d, "w1-t"), vec!["shell", "logs"]);
    assert!(t.hidden.is_empty() && t.hidden_by.is_none());
    assert_eq!(d.pane("logs").unwrap().2.terminal.as_deref(), Some("t5"));
    // Unhide puts them beside what is on screen, across its direction.
    ok(&mut d, split_op("shell", Dir::Horizontal, "x"));
    ok(&mut d, WsOp::HideOthers { pane: s("x") });
    ok(&mut d, split_op("x", Dir::Horizontal, "dbg"));
    ok(&mut d, WsOp::Unhide { tab: s("w1-t") });
    let Layout::Split { dir, children, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!((*dir, children.len()), (Dir::Vertical, 3));
}

fn req(dir: Dir) -> SplitRequest {
    SplitRequest { dir, size: None, name: None, command: None, no_focus: false, reuse: false }
}

fn planned(d: &mut WsDoc, target: &str, new_id: &str, r: &SplitRequest) -> (String, Option<String>) {
    let (ops, id, old) = plan_split(d, target, new_id, r).unwrap();
    for op in &ops {
        apply(d, op).unwrap();
    }
    (id, old)
}

#[test]
fn pane_split_sets_command_name_and_focuses_the_new_pane() {
    let mut d = base();
    let r = SplitRequest { name: Some(s(" out ")), command: Some(s("make run")), ..req(Dir::Vertical) };
    let (id, old) = planned(&mut d, "w1-p", "b", &r);
    assert_eq!((id.as_str(), old), ("b", None));
    let p = d.pane("b").unwrap().2;
    assert_eq!((p.name.as_deref(), p.command.as_deref()), (Some("out"), Some("make run")));
    assert_eq!(d.tab("w1-t").unwrap().1.focus, "b");
    let Layout::Split { dir, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(*dir, Dir::Vertical);
}

#[test]
fn pane_split_no_focus_keeps_the_previous_focus() {
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "a"));
    ok(&mut d, WsOp::SetFocus { pane: s("w1-p") });
    planned(&mut d, "a", "b", &SplitRequest { no_focus: true, ..req(Dir::Horizontal) });
    assert_eq!(d.tab("w1-t").unwrap().1.focus, "w1-p");
}

#[test]
fn pane_split_size_is_the_new_panes_share() {
    let mut d = base();
    planned(&mut d, "w1-p", "b", &SplitRequest { size: Some(30), ..req(Dir::Horizontal) });
    let Layout::Split { sizes, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(sizes, &[7, 3]);
    // Joining a split of three (the old split gives its panes 1 and 3): the new pane gets a quarter, the others keep their ratio.
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "a"));
    ok(&mut d, WsOp::SetSizes { tab: s("w1-t"), path: vec![], sizes: vec![1, 3] });
    planned(&mut d, "w1-p", "b", &SplitRequest { size: Some(25), ..req(Dir::Horizontal) });
    let Layout::Split { sizes, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(sizes.len(), 3);
    let total: u32 = sizes.iter().map(|&x| x as u32).sum();
    assert_eq!(sizes[1] as u32 * 4, total, "{sizes:?}");
    assert_eq!(sizes[0] * 3, sizes[2], "{sizes:?}");
    // A nested split is addressed by its path.
    let mut d = base();
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "a"));
    planned(&mut d, "a", "b", &SplitRequest { size: Some(10), ..req(Dir::Vertical) });
    let Layout::Split { children, sizes, .. } = &d.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(sizes, &[1, 1], "the outer split is untouched");
    let Layout::Split { sizes, .. } = &children[1] else { panic!() };
    assert_eq!(sizes, &[9, 1]);
}

#[test]
fn share_for_keeps_proportions_and_fits_u16() {
    assert_eq!(share_for(&[1, 1], 1, 50), [1, 1]);
    assert_eq!(share_for(&[4, 2, 1], 2, 50), [2, 1, 3]);
    let v = share_for(&[60000, 5000, 1], 2, 90);
    assert!(v.iter().all(|&x| x >= 1));
    assert!(v[2] > v[0], "{v:?}");
}

#[test]
fn pane_split_validation() {
    let mut d = base();
    let e = |d: &WsDoc, t: &str, r: &SplitRequest| plan_split(d, t, "b", r).unwrap_err();
    assert!(e(&d, "zz", &req(Dir::Horizontal)).contains("no pane"));
    assert!(e(&d, "w1-p", &SplitRequest { size: Some(0), ..req(Dir::Horizontal) }).contains("--size"));
    assert!(e(&d, "w1-p", &SplitRequest { size: Some(91), ..req(Dir::Horizontal) }).contains("--size"));
    assert!(e(&d, "w1-p", &SplitRequest { reuse: true, ..req(Dir::Horizontal) }).contains("--name"));
    assert!(e(&d, "w1-p", &SplitRequest { name: Some(s(" ")), ..req(Dir::Horizontal) }).contains("empty"));
    ok(&mut d, split_op("w1-p", Dir::Horizontal, "b"));
    assert!(plan_split(&d, "w1-p", "b", &req(Dir::Horizontal)).unwrap_err().contains("already used"));
}

#[test]
fn pane_split_reuse_restarts_a_named_pane_of_the_same_workspace() {
    let mut d = base();
    add_ws(&mut d, "p1", "w2", "other");
    let named = |n: &str| SplitRequest { name: Some(s(n)), command: Some(s("new cmd")), reuse: true, ..req(Dir::Horizontal) };
    planned(&mut d, "w1-p", "b", &SplitRequest { name: Some(s("out")), command: Some(s("old")), ..req(Dir::Horizontal) });
    ok(&mut d, WsOp::SetTerminal { pane: s("b"), terminal: Some(s("t5")) });
    // Same name in another workspace is not a match: a normal split.
    let (id, old) = planned(&mut d, "w2-p", "c", &named("out"));
    assert_eq!((id.as_str(), old), ("c", None));
    // In the same workspace the pane is reused: new command, no terminal, old one reported.
    let panes = d.workspace("w1").unwrap().1.panes().len();
    let (id, old) = planned(&mut d, "w1-p", "e", &named("out"));
    assert_eq!((id.as_str(), old.as_deref()), ("b", Some("t5")));
    let p = d.pane("b").unwrap().2;
    assert_eq!((p.command.as_deref(), p.terminal.as_deref()), (Some("new cmd"), None));
    assert_eq!(d.workspace("w1").unwrap().1.panes().len(), panes, "no new pane");
    // Without a match it splits.
    let (id, _) = planned(&mut d, "w1-p", "f", &named("dap"));
    assert_eq!(id, "f");
    assert_eq!(d.pane("f").unwrap().2.name.as_deref(), Some("dap"));
}

#[test]
fn pane_by_name_looks_through_all_tabs() {
    let mut d = base();
    ok(&mut d, WsOp::AddTab { workspace: s("w1"), id: s("t2"), name: s("x"), pane_id: s("q") });
    ok(&mut d, WsOp::RenamePane { pane: s("q"), name: Some(s("repl")) });
    let w = &d.workspace("w1").unwrap().1;
    assert_eq!(w.pane_by_name("repl").map(|p| p.id.as_str()), Some("q"));
    assert!(w.pane_by_name("nope").is_none());
}

#[test]
fn resize_pane_keeps_five_percent_floor_even_when_weights_exceed_100() {
    let mut d = base();
    ok(&mut d, WsOp::SplitPane { pane: s("w1-p"), dir: Dir::Horizontal, new_id: s("p2") });
    let tab_id = d.workspace("w1").unwrap().1.tabs[0].id.clone();
    // Simulate dragged weights whose sum is 400 (5% floor should be 20, not 5).
    ok(&mut d, WsOp::SetSizes { tab: tab_id.clone(), path: vec![], sizes: vec![200, 200] });
    for _ in 0..50 {
        ok(&mut d, WsOp::ResizePane { tab: tab_id.clone(), pane: s("w1-p"), dir: Dir::Horizontal, delta: 20 });
    }
    let Layout::Split { sizes, .. } = &d.workspace("w1").unwrap().1.tabs[0].layout else {
        panic!("expected split");
    };
    assert_eq!(sizes, &[380, 20], "donor must stop at 5% of sum (20), not 5");
}

#[test]
fn unknown_keys_survive_a_rewrite_at_every_level() {
    // A newer Hiero wrote keys this one doesn't know; an edit here must keep them.
    let v = json!({"projects": [{"id": "p", "name": "n", "new_p": 1, "workspaces": [{"id": "w", "name": "x", "new_w": 2, "tabs": [
        {"id": "t", "name": "shell", "new_t": 3, "layout": {"type": "pane", "id": "a", "new_pane": {"k": 4}}}
    ]}]}]});
    let mut d = WsDoc::from_value(&v).unwrap();
    ok(&mut d, WsOp::RenameProject { id: s("p"), name: s("m") });
    let out = serde_json::to_value(&d).unwrap();
    let p = &out["projects"][0];
    assert_eq!((p["new_p"].clone(), p["workspaces"][0]["new_w"].clone()), (json!(1), json!(2)));
    let t = &p["workspaces"][0]["tabs"][0];
    assert_eq!((t["new_t"].clone(), t["layout"]["new_pane"].clone()), (json!(3), json!({"k": 4})));
}

#[tokio::test]
async fn update_refuses_to_write_over_an_unreadable_doc() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (ours, theirs) = tokio::io::duplex(64 * 1024);
    let (r, w) = tokio::io::split(ours);
    let (client, _) = hc_client::Client::from_parts(r, w, false);
    // A fake core whose document this version can't read; it records any write.
    let wrote = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = wrote.clone();
    tokio::spawn(async move {
        let (tr, mut tw) = tokio::io::split(theirs);
        let mut lines = BufReader::new(tr).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            let req: Value = serde_json::from_str(&l).unwrap();
            if req["method"] == "doc.set" {
                seen.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            let reply = json!({"jsonrpc": "2.0", "id": req["id"], "result": {"value": {"projects": "from the future"}, "version": 7}});
            let mut out = serde_json::to_vec(&reply).unwrap();
            out.push(b'\n');
            tw.write_all(&out).await.unwrap();
        }
    });
    let op = WsOp::AddProject { id: s("p"), name: s("n"), root: s("/") };
    assert!(super::update(&client, &[op]).await.is_err());
    assert!(super::load(&client).await.is_err());
    assert!(!wrote.load(std::sync::atomic::Ordering::SeqCst), "nothing may be written");
}

#[tokio::test]
async fn update_with_replans_sized_split_after_conflict() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (ours, theirs) = tokio::io::duplex(64 * 1024);
    let (r, w) = tokio::io::split(ours);
    let (client, _) = hc_client::Client::from_parts(r, w, false);

    // Fake core: first doc.get returns 1 pane (v1); first doc.set conflicts and
    // simulates another writer having already added pane "peer" in the same split (v2).
    let mut v1 = base();
    let v1_json = serde_json::to_value(&v1).unwrap();
    ok(&mut v1, split_op("w1-p", Dir::Horizontal, "peer"));
    let v2_json = serde_json::to_value(&v1).unwrap();

    tokio::spawn(async move {
        let (tr, mut tw) = tokio::io::split(theirs);
        let mut lines = BufReader::new(tr).lines();
        let mut version = 1u64;
        let mut current = v1_json;
        while let Ok(Some(l)) = lines.next_line().await {
            let req: Value = serde_json::from_str(&l).unwrap();
            let id = req["id"].clone();
            let reply = match req["method"].as_str().unwrap() {
                "doc.get" => json!({"jsonrpc": "2.0", "id": id, "result": {"value": current, "version": version}}),
                "doc.set" if version == 1 => {
                    version = 2;
                    current = v2_json.clone();
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "conflict", "data": {"kind": "conflict"}}})
                }
                "doc.set" => {
                    version += 1;
                    current = req["params"]["value"].clone();
                    json!({"jsonrpc": "2.0", "id": id, "result": {"version": version}})
                }
                other => panic!("unexpected {other}"),
            };
            let mut out = serde_json::to_vec(&reply).unwrap();
            out.push(b'\n');
            tw.write_all(&out).await.unwrap();
        }
    });

    let req = SplitRequest { size: Some(30), ..req(Dir::Horizontal) };
    let (doc, id) = super::update_with(&client, |d| {
        let (ops, id, _) = plan_split(d, "w1-p", "mine", &req)?;
        for op in &ops {
            apply(d, op)?;
        }
        Ok(id)
    })
    .await
    .expect("replanning inside update_with must survive concurrent split");
    assert_eq!(id, "mine");
    let Layout::Split { children, sizes, .. } = &doc.tab("w1-t").unwrap().1.layout else { panic!() };
    assert_eq!(children.len(), 3);
    assert_eq!(sizes.len(), 3);
}
