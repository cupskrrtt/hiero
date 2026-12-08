use super::pane::short_dir;
use super::*;
use crate::config::Prefix;
use crate::workspace::{Layout, Pane, Project, Tab, Workspace, WsDoc};
use crate::ws_app::{ConfirmKind, Field, Form, FormKind, Hit};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;

fn sample_app() -> WsApp {
    let mut app = WsApp::new(Prefix::Ctrl('b'), None);
    let doc = WsDoc {
        projects: vec![Project {
            id: "p1".into(),
            name: "shosha".into(),
            root: "/tmp".into(),
            collapsed: false,
            env: Default::default(),
            extra: Default::default(),
            workspaces: vec![Workspace {
                id: "w1".into(),
                name: "frontend".into(),
                folder: "/tmp".into(),
                active_tab: 0,
                worktree: None,
                workflow: None,
                extra: Default::default(),
                tabs: vec![
                    Tab {
                        id: "t1".into(),
                        name: "editor".into(),
                        layout: Layout::Pane(Pane { name: Some("nvim".into()), ..Pane::shell("pn1") }),
                        focus: "pn1".into(),
                        hidden: Vec::new(),
                        hidden_by: None,
                        extra: Default::default(),
                    },
                    Tab {
                        id: "t2".into(),
                        name: "shell".into(),
                        layout: Layout::Pane(Pane::shell("pn2")),
                        focus: "pn2".into(),
                        hidden: Vec::new(),
                        hidden_by: None,
                        extra: Default::default(),
                    },
                ],
            }],
        }],
        ..Default::default()
    };
    app.on_doc(doc);
    app.open = Some("w1".into());
    app.set_screen(Rect::new(0, 0, 100, 30));
    app
}

fn render_lines(app: &WsApp, theme: &Theme) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    term.draw(|f| draw(f, app, theme)).unwrap();
    let buf = term.backend().buffer();
    (0..30)
        .map(|y| (0..100).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect()
}

#[test]
fn renders_minimal_sidebar_breadcrumb_and_prefix_sheet() {
    let mut app = sample_app();
    let theme = Theme::default();

    // Sidebar focused: HIERO header + full rounded pane border + SIDEBAR badge.
    let lines = render_lines(&app, &theme);
    assert!(lines[0].contains("HIERO"));
    assert!(lines[0].contains("1 editor"));
    assert!(lines[1].contains('╭'), "workspace pane always has a clear rounded border");
    assert!(lines[29].contains("SIDEBAR"));

    // Workspace focused: zero-chrome bottom bar (no NORMAL bar on row 29).
    app.focus = Focus::Workspace;
    let lines = render_lines(&app, &theme);
    assert!(!lines[29].contains("NORMAL") && !lines[29].contains("SIDEBAR"));

    // Rail mode: compact 4-col rail shows project initial + breadcrumb in top bar.
    app.sidebar_rail = true;
    app.set_screen(Rect::new(0, 0, 100, 30));
    let lines = render_lines(&app, &theme);
    assert!(lines[0].contains("shosha › frontend"), "rail mode shows breadcrumb: {}", lines[0]);
    assert!(lines[1].starts_with(" S "), "rail shows project initial: {}", lines[1]);

    // Focusing sidebar in rail mode opens full overlay drawer with active panes section.
    app.focus = Focus::Sidebar;
    let lines = render_lines(&app, &theme);
    assert!(lines[0].contains("HIERO") && lines[0].contains("RAIL"));
    assert!(lines.iter().any(|l| l.contains("─ panes ")), "drawer shows inline active panes");

    // Sidebar hidden: breadcrumb appears in the top bar.
    app.focus = Focus::Workspace;
    app.set_sidebar(None, true);
    let lines = render_lines(&app, &theme);
    assert!(lines[0].contains("shosha › frontend"));

    // Prefix armed: floating bottom bar + columnar cheat sheet appear.
    app.armed = true;
    let lines = render_lines(&app, &theme);
    assert!(lines[29].contains("PREFIX"));
    let sheet = lines[20..29].join("\n");
    assert!(sheet.contains("Panes") && sheet.contains("Tabs") && sheet.contains("v/s") && sheet.contains("copy"));
}

#[test]
fn confirm_dialog_and_theme_picker_and_tab_overflow_render() {
    let mut app = sample_app();
    let theme = Theme::default();

    // Structured confirm dialog shows keycap actions.
    app.dialog = Some(Dialog::Confirm {
        kind: ConfirmKind::Delete { id: "w1".into(), worktree: None },
        message: "Delete workspace \"frontend\"?".into(),
    });
    let lines = render_lines(&app, &theme);
    let screen = lines.join("\n");
    assert!(screen.contains("[y]") && screen.contains("[k]") && screen.contains("[n]"));

    // Theme picker renders all presets without dimming backdrop.
    app.dialog = Some(Dialog::Theme { index: 1, previous: None });
    let lines = render_lines(&app, &theme);
    let screen = lines.join("\n");
    assert!(screen.contains("tokyo-night") && screen.contains("catppuccin-mocha"));

    // Tab overflow with many tabs shows ‹/› and hidden pane count.
    app.dialog = None;
    let ws = &mut app.doc.projects[0].workspaces[0];
    for i in 3..=12 {
        ws.tabs.push(Tab {
            id: format!("t{i}"),
            name: format!("workspace-tab-{i}"),
            layout: Layout::Pane(Pane::shell(&format!("pn{i}"))),
            focus: format!("pn{i}"),
            hidden: if i == 12 { vec![Pane::shell("h1")] } else { Vec::new() },
            hidden_by: None,
            extra: Default::default(),
        });
    }
    ws.active_tab = 11;
    let lines = render_lines(&app, &theme);
    assert!(lines[0].contains('‹'), "expected left overflow indicator: {}", lines[0]);
    assert!(lines[0].contains("1 hidden"), "expected hidden pane indicator: {}", lines[0]);
    assert!(lines[0].contains("12 workspace-tab-12"), "active tab must stay visible: {}", lines[0]);
}

#[test]
fn dialogs_do_not_panic_on_narrow_terminal() {
    let mut app = sample_app();
    app.set_screen(Rect::new(0, 0, 20, 10));
    let theme = Theme::default();
    let mut term = Terminal::new(TestBackend::new(20, 10)).unwrap();

    for dialog in [
        Dialog::Confirm { kind: ConfirmKind::Delete { id: "w1".into(), worktree: None }, message: "Delete?".into() },
        Dialog::Theme { index: 0, previous: None },
        Dialog::Help(0),
        Dialog::Form(Form {
            kind: FormKind::Rename { id: "w1".into() },
            title: "rename".into(),
            fields: vec![Field {
                label: "name",
                placeholder: "",
                is_dir: false,
                toggle: None,
                input: crate::widgets::TextInput::new("frontend"),
            }],
            focus: 0,
            error: None,
        }),
    ] {
        app.dialog = Some(dialog);
        term.draw(|f| draw(f, &app, &theme)).unwrap();
    }
}

#[test]
fn sidebar_hit_test_hits_bottom_panes_drawer_rows() {
    let mut app = sample_app();
    app.focus = Focus::Sidebar;
    app.set_screen(Rect::new(0, 0, 100, 15));
    // With height 15, inner height is 13 (>= 9), so row 12 is the `─ panes ─` header
    // and row 13 is the first active pane row (`pn1`).
    assert_eq!(app.hit_test(2, 12), Hit::Nothing);
    assert_eq!(app.hit_test(2, 13), Hit::SidebarPane("pn1".into()));
    // Clicking row 1 (first inner row) hits project `p1`.
    assert_eq!(app.hit_test(2, 1), Hit::Sidebar("p1".into()));
}

#[test]
fn dialog_dims_backdrop() {
    let mut app = sample_app();
    app.dialog = Some(Dialog::Help(0));
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    term.draw(|f| draw(f, &app, &Theme::default())).unwrap();
    // Top-left cell (behind the centered help dialog) must be dimmed.
    assert!(term.backend().buffer()[(1, 0)].modifier.contains(Modifier::DIM));
}

#[test]
fn short_dir_formats_relative_and_basename() {
    assert_eq!(short_dir("/home/cup/project/hiero", "/home/cup/project/hiero").as_deref(), Some("hiero"));
    assert_eq!(
        short_dir("/home/cup/project/hiero/crates/hiero", "/home/cup/project/hiero").as_deref(),
        Some("crates/hiero")
    );
    assert_eq!(short_dir("/etc/nginx/conf.d", "/home/cup/project/hiero").as_deref(), Some("conf.d"));
    assert_eq!(short_dir("", "/tmp"), None);
}

#[test]
fn shell_pane_shows_folder_and_copy_draws_matches_and_scrollbar() {
    use crate::copy::Copy;
    use crate::widgets::PaneView;
    use crossterm::event::{KeyCode, KeyEvent};

    let mut app = sample_app();
    // Switch to tab 2 (the unnamed shell pane `pn2`) and give it a subdirectory cwd.
    app.doc.projects[0].workspaces[0].folder = "/home/cup/project/hiero".into();
    app.doc.projects[0].workspaces[0].active_tab = 1;
    if let Layout::Pane(p) = &mut app.doc.projects[0].workspaces[0].tabs[1].layout {
        p.cwd = Some("/home/cup/project/hiero/crates/hiero".into());
    }
    app.focus = Focus::Workspace;

    // Attach a synthetic PaneView with enough output to produce scrollback.
    let mut view = PaneView::new("t2".into(), 72, 26, 200);
    let mut feed = String::new();
    for i in 0..60 {
        feed.push_str(&format!("line {i:02} alpha beta\r\n"));
    }
    view.parser.process(feed.as_bytes());
    let mut c = Copy::new("pn2".into(), (72, 26), 1, view.parser.screen());
    // Search for "alpha" so matches are highlighted.
    for ch in "/alpha".chars() {
        c.key(view.parser.screen_mut(), KeyEvent::from(KeyCode::Char(ch)));
    }
    c.key(view.parser.screen_mut(), KeyEvent::from(KeyCode::Enter));
    let mut slot = crate::ws_app::Slot::default();
    slot.view = Some(view);
    app.slots.insert("pn2".into(), slot);
    app.copy = Some(c);

    let theme = Theme::default();
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    term.draw(|f| draw(f, &app, &theme)).unwrap();
    let buf = term.backend().buffer();

    // Pane top title row (y = 1) shows `shell · crates/hiero`.
    let top_row: String = (26..100).map(|x| buf[(x, 1)].symbol()).collect();
    assert!(top_row.contains("shell · crates/hiero"), "got: {top_row}");

    // Right border (x = 99) has at least one scrollbar thumb cell `┃`.
    let has_thumb = (2..28).any(|y| buf[(99, y)].symbol() == "┃");
    assert!(has_thumb, "expected copy-mode scrollbar thumb on right border");

    // At least one cell on screen has the search match background color.
    let match_bg = theme.copy_match().bg;
    let has_match = (2..28).any(|y| (27..99).any(|x| Some(buf[(x, y)].bg) == match_bg));
    assert!(has_match, "expected search match highlight");
}

#[test]
fn inbox_modal_and_pane_telemetry_render() {
    let mut app = sample_app();
    app.focus = Focus::Workspace;
    // Attach a live terminal with progress & blocked message to pane `pn1`.
    if let Layout::Pane(p) = &mut app.doc.projects[0].workspaces[0].tabs[0].layout {
        p.terminal = Some("t1".into());
    }
    let t = hc_client::Terminal {
        address: "t1".into(),
        name: None,
        labels: Default::default(),
        argv: vec!["claude".into()],
        cwd: "/tmp".into(),
        state: hc_client::TerminalState::Live,
        created_ms: 0,
        finished_ms: None,
        cols: 80,
        rows: 24,
        title: String::new(),
        turn: 4,
        status: Some(hc_client::Status {
            state: "blocked".into(),
            app: "claude".into(),
            kind: Some("permission".into()),
            msg: "Allow Bash?".into(),
            progress: Some(50),
            title: String::new(),
        }),
        status_ms: Some(1_000),
        records: Default::default(),
        reported: true,
        foreground: None,
        pid: None,
        parent: None,
        template: None,
        keep: false,
        reason: None,
        exit_code: None,
        signal: None,
    };
    app.set.reset(1, vec![t]);

    let theme = Theme::default();
    let lines = render_lines(&app, &theme);
    let screen = lines.join("\n");
    assert!(screen.contains("▰▰▱▱ 50%"), "expected progress bar in pane header: {screen}");
    assert!(screen.contains("permission: Allow Bash?"), "expected status pill on pane border: {screen}");

    // Open the Agent Inbox modal and populate preview text.
    app.open_inbox();
    app.on_preview("t1", Ok("Do you want to run `cargo test`? (y/n)".into()));
    let lines = render_lines(&app, &theme);
    let screen = lines.join("\n");
    assert!(screen.contains("Agent Inbox"), "expected inbox title: {screen}");
    assert!(screen.contains("Do you want to run `cargo test`?"), "expected preview content: {screen}");
    assert!(screen.contains("approve/deny"), "expected inbox footer hints: {screen}");
}

#[test]
fn renders_git_status_and_worktree_delete_and_attention_pill_hit() {
    let mut app = sample_app();
    app.git_info.insert("/tmp".into(), crate::git::GitInfo { branch: "feat/wt".into(), dirty: true });
    let theme = Theme::default();

    // Inflated sidebar shows workspace git branch + dirty marker.
    let lines = render_lines(&app, &theme);
    assert!(lines.iter().any(|l| l.contains("frontend") && l.contains("feat/wt*")), "{}", lines.join("\n"));

    // Rail mode breadcrumb also shows git branch + dirty marker.
    app.sidebar_rail = true;
    app.focus = Focus::Workspace;
    app.set_screen(Rect::new(0, 0, 100, 30));
    let lines = render_lines(&app, &theme);
    assert!(lines[0].contains("shosha › frontend  feat/wt*"), "{}", lines[0]);

    // Top-right attention pill is hit-tested accurately and opens Agent Inbox on click.
    let mut doc = app.doc.clone();
    crate::workspace::apply(&mut doc, &crate::workspace::WsOp::SetTerminal { pane: "pn1".into(), terminal: Some("t1".into()) }).unwrap();
    app.on_doc(doc);
    let mut t: hc_client::Terminal = serde_json::from_value(serde_json::json!({
        "address": "t1",
        "state": "live",
        "status": { "state": "blocked", "kind": "permission", "msg": "ok?" }
    }))
    .unwrap();
    t.reported = true;
    app.set.reset(1, vec![t]);
    let (from, w) = attention_pill_span(&app).expect("attention pill visible");
    let tabs_x = areas(app.screen_rect(), false, app.sidebar_cols()).tabs.x;
    assert_eq!(app.hit_test(tabs_x + from + w / 2, 0), Hit::AttentionPill);
    app.on_mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: tabs_x + from + w / 2,
        row: 0,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    assert!(matches!(app.dialog, Some(Dialog::Inbox(_))));

    // Worktree delete dialog renders `[w] delete + remove worktree`.
    app.dialog = Some(Dialog::Confirm {
        kind: ConfirmKind::Delete {
            id: "w1".into(),
            worktree: Some(crate::workspace::Worktree { repo: "/repo".into(), branch: "feat/wt".into() }),
        },
        message: "Delete workspace \"frontend\"?".into(),
    });
    let screen = render_lines(&app, &theme).join("\n");
    assert!(screen.contains("[w] delete + remove worktree"), "{screen}");
}

#[test]
fn non_dimmed_overlay_cutting_wide_char_restores_cleanly_on_close() {
    use crate::widgets::PaneView;

    let mut app = sample_app();
    app.sidebar_rail = true;
    app.focus = Focus::Workspace;
    app.set_screen(Rect::new(0, 0, 100, 30));
    // Rail width is 4, pane starts at x=4, inner starts at x=5.
    // Theme picker is non-dimmed (`dim: false`) and centered: w=38, x=(100-38)/2 = 31.
    // Put wide chars across row 0 of the pane so one straddles x=30..31 (left edge)
    // and another straddles x=68..69 (right edge): col 25 is x=30, col 63 is x=68.
    let mut view = PaneView::new("t1".into(), 94, 27, 0);
    let mut line = String::new();
    for _ in 0..46 {
        line.push('漢');
    }
    // Shift by 1 space so '漢' sits at even x (30..31 and 68..69).
    view.parser.process(format!("\x1b[12;1H {line}").as_bytes());
    let mut slot = crate::ws_app::Slot::default();
    slot.view = Some(view);
    app.slots.insert("pn1".into(), slot);

    let theme = Theme::default();
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    // Frame 1: pane with wide chars at (30..31, 13) and (68..69, 13).
    term.draw(|f| draw(f, &app, &theme)).unwrap();
    assert_eq!(term.backend().buffer()[(30, 13)].symbol(), "漢");
    assert_eq!(term.backend().buffer()[(68, 13)].symbol(), "漢");
    // Frame 2: non-dimmed theme picker opens at x=31..69, cutting (30..31) at its
    // left edge and (68..69) at its right edge.
    app.dialog = Some(Dialog::Theme { index: 0, previous: None });
    term.draw(|f| draw(f, &app, &theme)).unwrap();
    assert_eq!(term.backend().buffer()[(30, 13)].symbol(), " ", "left-edge cut wide char must be blanked while overlay is open");
    assert_eq!(term.backend().buffer()[(69, 13)].symbol(), " ", "right-edge orphaned continuation must be blanked");
    // Frame 3: theme picker closes; normal diff (no invalidate_screen) must re-emit
    // both cut wide chars because their lead cells changed while the overlay was open.
    app.dialog = None;
    term.draw(|f| draw(f, &app, &theme)).unwrap();
    assert_eq!(term.backend().buffer()[(30, 13)].symbol(), "漢", "left-edge wide char must be re-emitted on close");
    assert_eq!(term.backend().buffer()[(68, 13)].symbol(), "漢", "right-edge wide char must be re-emitted on close");
}

#[test]
fn workflow_modal_renders_stages_and_approval_banner() {
    let mut app = sample_app();
    app.workflows.runs.insert("w1".into(), crate::workflow::WorkflowRun {
        id: "r1".into(),
        workspace: "w1".into(),
        tab: "t1".into(),
        task: "build parser".into(),
        run_dir: "/tmp/r1".into(),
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
        driver: "d1".into(),
        note: String::new(),
    });
    let theme = Theme::default();
    let bar = render_lines(&app, &theme)[0].clone();
    assert!(bar.contains("flow approve (2/3)"), "{bar}");
    app.dialog = Some(Dialog::Workflow(crate::ws_app::WorkflowModal { workspace: "w1".into(), cursor: 0 }));
    let screen = render_lines(&app, &theme).join("\n");
    assert!(screen.contains("workflow · frontend (default)"), "{screen}");
    assert!(screen.contains("APPROVE"), "{screen}");
    assert!(screen.contains("plan"), "{screen}");
    assert!(screen.contains("[gate]"), "{screen}");
    assert!(screen.contains("verify"), "{screen}");
    assert!(screen.contains("[fail→code ×2]"), "{screen}");
}
