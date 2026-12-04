//! Pane attachment, restore, resync, stream output, and copy mode glue.

use super::*;

impl WsApp {
    // ---- the panes ------------------------------------------------------------

    /// The open workspace and its active tab.
    pub fn active(&self) -> Option<(&Workspace, &Tab)> {
        let (_, w) = self.doc.workspace(self.open.as_deref()?)?;
        let t = w.tabs.get(w.active_tab).or(w.tabs.first())?;
        Some((w, t))
    }

    /// The pane of the active tab that has the keyboard.
    pub fn focused_pane(&self) -> Option<String> {
        let (_, t) = self.active()?;
        let p = t.layout.find(&t.focus).or_else(|| t.layout.panes().into_iter().next())?;
        Some(p.id.clone())
    }

    pub fn zoomed(&self) -> bool {
        self.active().is_some_and(|(_, t)| self.zoom.as_deref() == Some(t.id.as_str()))
    }

    /// Where the panes of the active tab are drawn (outer cells, borders
    /// included). Zoomed: only the focused pane, over the whole area.
    pub fn pane_rects(&self) -> Vec<(String, Rect)> {
        let Some((_, t)) = self.active() else { return vec![] };
        if self.zoomed()
            && let Some(f) = self.focused_pane()
        {
            return vec![(f, self.panes_area)];
        }
        workspace::rects(&t.layout, self.panes_area)
    }

    /// Current terminal screen rectangle.
    pub fn screen_rect(&self) -> Rect {
        self.screen
    }

    /// The cells the program gets inside a pane's border.
    pub(super) fn inner(r: Rect) -> (u16, u16) {
        (r.width.saturating_sub(2).max(1), r.height.saturating_sub(2).max(1))
    }

    pub(super) fn size_of(&self, pane: &str) -> (u16, u16) {
        let r = self.pane_rects().into_iter().find(|(id, _)| id == pane).map(|(_, r)| r);
        Self::inner(r.unwrap_or(self.panes_area))
    }

    /// The screen changed size (or the banner came or went).
    /// Cheap when none of the screen, the banner and the sidebar changed.
    pub fn set_screen(&mut self, screen: Rect) {
        let key = (screen, self.disconnected.is_some(), self.sidebar_cols());
        if self.laid_out == Some(key) {
            return;
        }
        self.laid_out = Some(key);
        self.screen = screen;
        self.panes_area = ws_ui::areas(screen, self.disconnected.is_some(), self.sidebar_cols()).panes;
        self.sync();
    }

    /// Columns reserved beside the panes (0 when hidden, 4 in rail mode, `sidebar_w` when pinned).
    pub fn sidebar_cols(&self) -> u16 {
        if self.sidebar_hidden {
            0
        } else if self.sidebar_rail {
            ws_ui::RAIL_W
        } else {
            self.sidebar_w
        }
    }

    /// Columns drawn for the sidebar right now: expands to `sidebar_w` as an overlay
    /// drawer when in rail mode and focused, without resizing the panes behind it.
    pub fn sidebar_drawer_cols(&self) -> u16 {
        if self.sidebar_hidden {
            0
        } else if self.sidebar_rail && self.focus == Focus::Sidebar {
            self.sidebar_w
        } else {
            self.sidebar_cols()
        }
    }

    /// Prefix `m`: toggle between compact 4-col live agent rail and pinned full sidebar.
    pub(super) fn toggle_rail(&mut self) {
        self.sidebar_rail = !self.sidebar_rail;
        self.sidebar_hidden = false;
        self.relayout();
    }

    /// Apply the remembered sidebar state.
    pub fn set_sidebar(&mut self, width: Option<u16>, hidden: bool) {
        self.sidebar_w = width.unwrap_or(ws_ui::SIDEBAR_W).clamp(ws_ui::SIDEBAR_MIN, ws_ui::SIDEBAR_MAX);
        self.sidebar_hidden = hidden;
        self.relayout();
    }

    /// Lay the panes out again for the sidebar's new width; `sync` then
    /// resizes the streams and the parsers.
    pub(super) fn relayout(&mut self) {
        self.laid_out = None;
        self.set_screen(self.screen);
    }

    /// Prefix `b`: hide the sidebar (the workspace takes the width) or show it.
    /// A hidden sidebar can't keep the keyboard.
    pub(super) fn toggle_sidebar(&mut self) {
        self.sidebar_hidden = !self.sidebar_hidden;
        if self.sidebar_hidden && self.focus == Focus::Sidebar {
            self.focus = Focus::Workspace;
        }
        self.relayout();
    }

    /// Prefix `<` `>`: move the sidebar edge. Resizing shows a hidden sidebar.
    pub(super) fn resize_sidebar(&mut self, wider: bool) {
        let w = if wider { self.sidebar_w.saturating_add(SIDEBAR_STEP) } else { self.sidebar_w.saturating_sub(SIDEBAR_STEP) };
        self.sidebar_w = w.clamp(ws_ui::SIDEBAR_MIN, ws_ui::SIDEBAR_MAX);
        self.sidebar_hidden = false;
        self.relayout();
    }

    /// Once a second. A pane whose program the system took down (not one that
    /// was ended) starts again, but not at once: a core that is stopping marks
    /// its terminals finished a moment before the connection drops, and that
    /// case belongs to the reconnect.
    pub fn on_tick(&mut self) {
        self.sync();
        if self.client_up && self.disconnected.is_none() {
            self.recover_lost(false);
            self.sweep_orphans(Instant::now());
            self.save_cwds();
            self.refresh_inbox_preview();
        }
    }

    /// Record where each pane's program is now (`cd` in a shell), so that
    /// after a core restart the pane starts in that folder again.
    pub(super) fn save_cwds(&mut self) {
        if !self.synced || self.reconnected {
            return;
        }
        let ops = workspace::cwd_ops(&self.doc, &self.set);
        if !ops.is_empty() {
            self.edit_all(ops);
        }
    }

    /// End programs labelled with a pane that their (still existing) workspace
    /// no longer has, on screen or hidden, once they have been like that for
    /// `ORPHAN_AFTER`: a pane closed while the document never recorded its
    /// terminal, for one. A workspace that is gone is left alone: deleting one
    /// can keep its programs on purpose.
    pub(super) fn sweep_orphans(&mut self, now: Instant) {
        if !self.synced || self.reconnected {
            return;
        }
        let mut still = HashMap::new();
        let mut kill = vec![];
        for t in self.set.terminals.values() {
            if t.state != hc_client::TerminalState::Live || self.self_addr.as_deref() == Some(t.address.as_str()) {
                continue;
            }
            let (Some(ws), Some(pane)) = (t.labels.get(LABEL_WS), t.labels.get(LABEL_PANE)) else { continue };
            let Some((_, w)) = self.doc.workspace(ws) else { continue };
            if w.all_panes().iter().any(|p| &p.id == pane) {
                continue;
            }
            let since = self.orphans.get(&t.address).copied().unwrap_or(now);
            if now.duration_since(since) >= ORPHAN_AFTER {
                kill.push(t.address.clone());
            } else {
                still.insert(t.address.clone(), since);
            }
        }
        self.orphans = still;
        if !kill.is_empty() {
            tracing::info!("ending programs whose pane is gone: {kill:?}");
            self.actions.push(Action::Kill(kill));
        }
    }

    /// Live programs labelled `key` = one of `values`: also the ones the
    /// document lost track of.
    pub(super) fn labelled(&self, key: &str, values: &[String]) -> Vec<String> {
        self.set
            .terminals
            .values()
            .filter(|t| t.state == hc_client::TerminalState::Live && t.labels.get(key).is_some_and(|v| values.contains(v)))
            .map(|t| t.address.clone())
            .collect()
    }

    /// A connection that can send requests is up (also again after a restart).
    pub fn on_connected(&mut self) {
        self.client_up = true;
        self.try_recover();
    }

    /// Make the open panes match what the document says is on screen: close
    /// the ones that left, open the new ones (attach if the terminal still
    /// runs, else start one), and resize the ones whose rectangle changed.
    /// Safe to call at any time; it only acts on differences.
    pub fn sync(&mut self) {
        self.sync_panes();
        self.check_copy();
    }

    pub(super) fn sync_panes(&mut self) {
        // Before the first snapshot every terminal looks missing. After a
        // reconnect the same holds until the panes have been checked.
        if !self.synced || self.reconnected {
            return;
        }
        let (panes, tab) = match self.active() {
            Some((_, t)) => (t.layout.panes().iter().map(|p| p.id.clone()).collect::<Vec<_>>(), t.id.clone()),
            None => (vec![], String::new()),
        };
        if self.zoom.as_ref().is_some_and(|z| *z != tab) {
            self.zoom = None;
        }
        // Off screen, a pane keeps its stream while its program runs (see
        // `Slot`); one that never attached, failed or ended starts over when
        // it is shown again.
        let mut gone: Vec<String> = self
            .slots
            .iter()
            .filter(|(id, s)| !(panes.contains(id) || s.live() && self.doc.has_pane(id)))
            .map(|(id, _)| id.clone())
            .collect();
        gone.sort();
        for id in gone {
            self.slots.remove(&id);
            self.actions.push(Action::Detach(id));
        }
        for (id, slot) in &mut self.slots {
            let shown = panes.contains(id);
            // Back on screen: take the terminal's own picture again, in
            // case ours drifted while nobody looked.
            if shown && !slot.shown && slot.live() {
                slot.resync_at = Some(Instant::now() + RESYNC_DELAY);
            }
            slot.shown = shown;
        }
        let rects: HashMap<String, Rect> = self.pane_rects().into_iter().collect();
        for id in &panes {
            if !self.slots.contains_key(id) {
                if !self.starting.contains(id) {
                    self.open_slot(id, false, false);
                }
                continue;
            }
            let (Some(slot), Some(r)) = (self.slots.get_mut(id), rects.get(id)) else { continue };
            let size = Self::inner(*r);
            if let Some(view) = &mut slot.view
                && slot.size != size
            {
                slot.size = size;
                view.resize(size.0, size.1);
                if let Some(next) = &mut slot.pending {
                    next.resize(size.0, size.1);
                }
                // Our screen and the terminal's now differ: the terminal
                // rewraps long lines and brings history back when it grows,
                // ours only cuts and pads. Take the real one once this settles.
                slot.resync_at = Some(Instant::now() + RESYNC_DELAY);
                self.actions.push(Action::Resize { pane: id.clone(), cols: size.0, rows: size.1 });
                if view.parser.screen().in_band_resize() {
                    self.actions.push(Action::SizeReport { pane: id.clone(), cols: size.0, rows: size.1 });
                }
            }
        }
        self.restore_hidden();
    }

    // ---- copy mode ------------------------------------------------------------

    /// Copy mode and the screen it works on.
    pub(super) fn copy_parts(&mut self) -> Option<(&mut Copy, &mut vt100::Screen)> {
        let c = self.copy.as_mut()?;
        let view = self.slots.get_mut(&c.pane)?.view.as_mut()?;
        Some((c, view.parser.screen_mut()))
    }

    /// The copy mode of `pane` and its screen, for drawing.
    pub fn copy_of(&self, pane: &str) -> Option<&Copy> {
        self.copy.as_ref().filter(|c| c.pane == pane)
    }

    /// Start copy mode on `pane` (unless it already is). False when the pane
    /// has no screen.
    pub(super) fn enter_copy(&mut self, pane: &str) -> bool {
        if self.copy_of(pane).is_some() {
            return true;
        }
        self.exit_copy();
        let Some(slot) = self.slots.get_mut(pane) else { return false };
        let (size, attempt) = (slot.size, slot.attempt);
        let Some(view) = slot.view.as_mut() else { return false };
        let mut c = Copy::new(pane.to_string(), size, attempt, view.parser.screen());
        c.apply(view.parser.screen_mut());
        self.copy = Some(c);
        true
    }

    /// Leave copy mode, back to the live screen.
    pub fn exit_copy(&mut self) {
        let Some(c) = self.copy.take() else { return };
        if let Some(view) = self.slots.get_mut(&c.pane).and_then(|s| s.view.as_mut()) {
            view.parser.screen_mut().set_scrollback(0);
        }
    }

    /// Copy mode lasts while its pane has the focus and keeps its size and stream.
    pub(super) fn check_copy(&mut self) {
        let Some(c) = &self.copy else { return };
        let keep = self.focus == Focus::Workspace
            && self.focused_pane().as_deref() == Some(c.pane.as_str())
            && self.slots.get(&c.pane).is_some_and(|s| s.view.is_some() && s.size == c.size && s.attempt == c.attempt);
        if !keep {
            self.exit_copy();
        }
    }

    pub(super) fn do_copy(&mut self, step: Step) {
        match step {
            Step::Stay => {}
            Step::Exit => self.exit_copy(),
            Step::Note(m) => self.flash_error(&m),
            Step::Copy(text) => {
                self.exit_copy();
                if text.is_empty() {
                    self.flash_error("nothing to copy");
                    return;
                }
                let n = text.lines().count().max(1);
                self.flash_info(&format!("copied {n} line{}", if n == 1 { "" } else { "s" }));
                self.actions.push(Action::Clipboard(text));
            }
        }
    }

    pub(super) fn copy_key(&mut self, k: KeyEvent) {
        let Some((c, s)) = self.copy_parts() else {
            self.exit_copy();
            return;
        };
        let step = c.key(s, k);
        self.do_copy(step);
    }

    /// True while a pane border is being dragged with the mouse.
    pub fn is_dragging_border(&self) -> bool {
        matches!(self.drag, Some(Drag::Border { .. }))
    }

    /// True when any live on-screen pane is inside a synchronized update
    /// (`CSI ? 2026 h` .. `CSI ? 2026 l`).
    pub fn any_pane_syncing(&self) -> bool {
        self.slots.values().any(|s| {
            s.shown
                && s.view
                    .as_ref()
                    .is_some_and(|v| v.ended.is_none() && v.parser.screen().synchronized_output())
        })
    }

    /// Clear the outer terminal and re-take every live on-screen pane from the core.
    pub(super) fn redraw_all(&mut self) {
        self.actions.push(Action::Redraw);
        let now = Instant::now();
        for slot in self.slots.values_mut() {
            if slot.shown && slot.live() {
                slot.resync_at = Some(now);
            }
        }
        self.resync_due(now);
    }

    /// When the next resized pane wants its screen taken again.
    pub fn next_resync(&self) -> Option<Instant> {
        self.slots.values().filter_map(|s| s.resync_at).min()
    }

    /// Attach again to the panes whose resize has settled. The pane keeps
    /// showing its old stream until the new one is open, then swaps; the
    /// first thing a new stream sends is the terminal's real screen.
    pub fn resync_due(&mut self, now: Instant) {
        let mut due: Vec<String> =
            self.slots.iter().filter(|(_, s)| s.resync_at.is_some_and(|t| t <= now)).map(|(id, _)| id.clone()).collect();
        due.sort();
        for pane in due {
            let Some(slot) = self.slots.get_mut(&pane) else { continue };
            slot.resync_at = None;
            let Some(addr) = slot.view.as_ref().filter(|v| v.ended.is_none()).map(|v| v.addr.clone()) else { continue };
            self.next_attempt += 1;
            slot.resync = Some(self.next_attempt);
            let (cols, rows) = slot.size;
            self.actions.push(Action::Open { plan: Plan::Attach { pane, addr }, attempt: self.next_attempt, cols, rows });
        }
    }

    /// The terminal started in this run for `pane` that the terminal list
    /// does not show yet.
    pub(super) fn recently_started(&self, pane: &str) -> Option<String> {
        let addr = self.recent.get(pane)?;
        (self.terminal_of(pane).as_ref() == Some(addr) && self.set.get(addr).is_none()).then(|| addr.clone())
    }

    /// Terminal starts waiting in `actions`, with or without an attach.
    pub(super) fn queued_starts(&self) -> usize {
        let starts = |a: &&Action| matches!(a, Action::Start { .. } | Action::Open { plan: Plan::Start { .. }, .. });
        self.actions.iter().filter(starts).count()
    }

    /// After a core restart: check every pane against the new list of
    /// terminals and bring back what the restart rule says. Waits for the
    /// request connection, because starting needs it.
    pub(super) fn try_recover(&mut self) {
        if !self.reconnected || !self.client_up {
            return;
        }
        self.reconnected = false;
        // The new snapshot is the truth: starts and failures of the old
        // connection say nothing about it.
        self.recent.clear();
        self.failed.clear();
        let before = self.queued_starts();
        self.sync(); // the panes of the other tabs
        self.recover_lost(true); // the panes on screen
        self.sync();
        let n = self.queued_starts() - before;
        if n > 0 {
            self.flash_info(&format!("core restarted — restored {n} pane{}", if n == 1 { "" } else { "s" }));
        }
    }

    /// Panes on screen whose stream closed (or whose open failed while the
    /// core was away, after a reconnect): open them again when the restart
    /// rule says their terminal is gone or was taken down by the system. One
    /// that ended on its own or was killed stays as it is. After a reconnect
    /// (`reconnect`) the terminal list is fresh, so a stream that was only
    /// lost to a still-running terminal attaches again, and a terminal that
    /// is no longer listed counts as gone.
    pub(super) fn recover_lost(&mut self, reconnect: bool) {
        let mut lost: Vec<String> =
            self.slots.iter().filter(|(_, s)| s.lost || (reconnect && s.error.is_some())).map(|(id, _)| id.clone()).collect();
        lost.sort();
        for pane in lost {
            let t = self.terminal_of(&pane).and_then(|a| self.set.get(&a));
            let go = match fate(t) {
                Fate::Missing => reconnect || t.is_some(),
                Fate::Running => reconnect,
                Fate::Ended(_) => false,
            };
            if go {
                self.restart(&pane, false, false);
            }
        }
    }

    /// Start, in the background, the missing terminals of the panes that are
    /// not on screen (other tabs), so the whole workspace is running.
    pub(super) fn restore_hidden(&mut self) {
        let set = &self.set;
        self.recent.retain(|_, a| set.get(a).is_none());
        if !self.auto_restore {
            return;
        }
        let Some(ws) = self.open.clone() else { return };
        let Some((w, active)) = self.active().map(|(w, t)| (w, t.id.clone())) else { return };
        let panes: Vec<String> =
            w.tabs.iter().filter(|t| t.id != active).flat_map(|t| t.layout.panes()).map(|p| p.id.clone()).collect();
        for pane in panes {
            if self.starting.contains(&pane) || self.failed.contains(&pane) || self.recently_started(&pane).is_some() {
                continue;
            }
            if let Some(Plan::Start { pane, params }) = plan(&self.doc, &self.set, &ws, &pane, false) {
                self.starting.insert(pane.clone());
                self.actions.push(Action::Start { pane, params });
            }
        }
    }

    /// A background start finished (the terminal is recorded in the document
    /// before this arrives).
    pub fn on_started(&mut self, pane: &str, result: Result<String, String>) {
        self.starting.remove(pane);
        match result {
            Ok(addr) => {
                self.recent.insert(pane.to_string(), addr);
            }
            Err(e) => {
                self.failed.insert(pane.to_string());
                self.flash_error(&format!("can't restore a terminal: {e}"));
            }
        }
        self.sync();
    }

    /// `manual`: the person asked (Enter), so `restore = false` does not apply.
    pub(super) fn open_slot(&mut self, pane: &str, fresh: bool, manual: bool) {
        let Some(ws) = self.open.clone() else { return };
        let p = match self.recently_started(pane).filter(|_| !fresh) {
            Some(addr) => Plan::Attach { pane: pane.to_string(), addr },
            None => match plan(&self.doc, &self.set, &ws, pane, fresh) {
                Some(p) => p,
                None => return,
            },
        };
        // Never show Hiero inside itself: that pane would draw this screen
        // drawing itself. Enter still gives the pane a fresh terminal.
        let p = match p {
            Plan::Attach { pane, addr } if self.self_addr.as_deref() == Some(addr.as_str()) => {
                Plan::Ended { pane, addr, why: "this is Hiero itself".into() }
            }
            p => p,
        };
        self.failed.remove(pane);
        let (cols, rows) = self.size_of(pane);
        self.next_attempt += 1;
        let attempt = self.next_attempt;
        let mut slot =
            Slot { attempt, view: None, error: None, idle: false, size: (cols, rows), lost: false, resync_at: None, resync: None, pending: None, shown: true };
        match &p {
            Plan::Ended { addr, why, .. } => {
                let mut view = PaneView::new(addr.clone(), cols, rows, self.scrollback);
                view.ended = Some(why.clone());
                slot.view = Some(view);
                self.slots.insert(pane.to_string(), slot);
                return;
            }
            Plan::Start { .. } if !manual && !self.auto_restore => {
                slot.idle = true;
                self.slots.insert(pane.to_string(), slot);
                return;
            }
            Plan::Start { .. } => {
                self.starting.insert(pane.to_string());
            }
            Plan::Attach { .. } => {}
        }
        self.slots.insert(pane.to_string(), slot);
        self.actions.push(Action::Open { plan: p, attempt, cols, rows });
    }

    /// Open the workspace (when it is not open already).
    pub fn open_workspace(&mut self, id: &str) {
        if self.open.as_deref() != Some(id) {
            self.open = Some(id.to_string());
            self.sync();
        }
    }

    /// Enter on an ended pane starts a fresh shell (or its command) there; on a
    /// failed one it tries the same again. A start already underway is left alone.
    /// `manual` as in `open_slot`: a recovery on its own honours `restore = false`.
    pub(super) fn restart(&mut self, pane: &str, fresh: bool, manual: bool) {
        if self.starting.contains(pane) {
            return;
        }
        self.slots.remove(pane);
        self.actions.push(Action::Detach(pane.to_string()));
        // Off screen it opens when it is shown, at the size it then has.
        if self.on_screen(pane) {
            self.open_slot(pane, fresh, manual);
        }
    }

    /// An open attempt finished. False when the pane has moved on (another tab
    /// or workspace, or a newer attempt): the caller then closes the stream.
    pub fn on_opened(&mut self, pane: &str, attempt: u64, result: Result<(String, u16, u16), String>) -> bool {
        let was_start = self.starting.remove(pane);
        if was_start && let Ok((addr, ..)) = &result {
            self.recent.insert(pane.to_string(), addr.clone());
        }
        // A fresh attach of a resized pane: swap it in, or keep the old stream.
        if let Some(slot) = self.slots.get_mut(pane).filter(|s| s.resync == Some(attempt)) {
            slot.resync = None;
            let (Ok((addr, cols, rows)), false) = (result, slot.lost) else { return false };
            slot.attempt = attempt;
            // Shown from its first output on, so the pane never blinks empty.
            slot.pending = Some(PaneView::new(addr, cols, rows, self.scrollback));
            if let Some(view) = &mut slot.view {
                view.resize(cols, rows);
            }
            slot.size = (cols, rows);
            // The layout may have changed again while we were attaching.
            self.sync();
            return true;
        }
        let Some(slot) = self.slots.get_mut(pane).filter(|s| s.attempt == attempt) else { return false };
        let ok = result.is_ok();
        match result {
            Ok((addr, cols, rows)) => {
                slot.view = Some(PaneView::new(addr.clone(), cols, rows, self.scrollback));
                slot.size = (cols, rows);
                slot.error = None;
            }
            Err(e) => slot.error = Some(e),
        }
        // The layout may have changed while we were attaching.
        self.sync();
        ok
    }

    /// The pane is in the active tab.
    pub(super) fn on_screen(&self, pane: &str) -> bool {
        self.active().is_some_and(|(_, t)| t.layout.find(pane).is_some())
    }

    /// Output or the end of a pane's stream. True when the pane is on screen
    /// (there is something new to draw).
    pub fn on_stream(&mut self, pane: &str, msg: hc_client::StreamMsg) -> bool {
        use hc_client::StreamMsg;
        let on_screen = self.on_screen(pane);
        let Some(slot) = self.slots.get_mut(pane) else { return false };
        if matches!(msg, StreamMsg::Data(_))
            && let Some(next) = slot.pending.take()
        {
            slot.view = Some(next);
        }
        if matches!(msg, StreamMsg::Closed(_)) && !on_screen {
            // Nobody is looking: it starts over when it is shown again.
            self.slots.remove(pane);
            self.actions.push(Action::Detach(pane.to_string()));
            return false;
        }
        let Some(view) = slot.view.as_mut() else { return false };
        match msg {
            StreamMsg::Data(bytes) => {
                let before = view.parser.screen().in_band_resize();
                view.parser.process(&bytes);
                // Copy mode keeps showing the same lines while output arrives.
                if let Some(c) = self.copy.as_mut().filter(|c| c.pane == pane) {
                    c.apply(view.parser.screen_mut());
                }
                // Turned on now, or seen in the replay of an attach (which may
                // have resized the terminal under the program): report the size.
                if !before && view.parser.screen().in_band_resize() {
                    let (rows, cols) = view.parser.screen().size();
                    self.actions.push(Action::SizeReport { pane: pane.to_string(), cols: cols.get(), rows: rows.get() });
                }
            }
            StreamMsg::Resize { .. } => {}
            StreamMsg::Closed(reason) => {
                view.ended = Some(describe_close(reason.as_ref()));
                slot.lost = true;
                slot.pending = None;
            }
        }
        on_screen
    }

    fn focused_view(&self) -> Option<&PaneView> {
        self.focused_pane()
            .and_then(|id| self.slots.get(&id))
            .and_then(|s| s.view.as_ref())
    }

    /// The focused pane takes keys: attached and its program still runs.
    pub fn pane_live(&self) -> bool {
        self.focused_view().is_some_and(|v| v.ended.is_none())
    }

    /// Cursor-key mode of the focused pane's program, for encoding keys.
    pub fn focused_app_cursor(&self) -> bool {
        self.focused_view().is_some_and(|v| v.parser.screen().application_cursor())
    }

    pub fn focused_bracketed_paste(&self) -> bool {
        self.focused_view().is_some_and(|v| v.parser.screen().bracketed_paste())
    }

    pub fn focused_win32_input(&self) -> bool {
        self.focused_view().is_some_and(|v| v.parser.screen().win32_input_mode())
    }

    /// The terminal address recorded for a pane (visible or hidden).
    pub(super) fn terminal_of(&self, pane: &str) -> Option<String> {
        self.doc.any_pane(pane).and_then(|(_, _, p)| p.terminal.clone())
    }

    /// Apply edits to our copy right away (so the next key already sees them)
    /// and send them to the document.
    pub(super) fn edit_all(&mut self, ops: Vec<WsOp>) {
        if ops.is_empty() {
            return;
        }
        for op in &ops {
            let _ = workspace::apply(&mut self.doc, op);
        }
        self.actions.push(Action::Update(ops));
        self.sync();
    }

    pub(super) fn edit(&mut self, op: WsOp) {
        self.edit_all(vec![op]);
    }
}

fn describe_close(reason: Option<&serde_json::Value>) -> String {
    let Some(r) = reason else {
        return "stream closed".into();
    };
    let why = r.get("reason").and_then(|v| v.as_str()).unwrap_or("closed");
    match r.get("exit_code").and_then(|v| v.as_i64()) {
        Some(code) => format!("{why} (code {code})"),
        None => why.replace('_', " "),
    }
}
