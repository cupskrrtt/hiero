//! Mouse hit testing, clicks, wheel scrolling, and border dragging.

use super::*;

impl WsApp {
    // ---- mouse ----------------------------------------------------------------

    /// What is at screen cell (`x`, `y`), from the same geometry the screen
    /// is drawn with. Dialogs are not considered (the caller ignores the mouse then).
    pub fn hit_test(&self, x: u16, y: u16) -> Hit {
        let a = ws_ui::areas(self.screen, self.disconnected.is_some(), self.sidebar_cols());
        let inside = |r: Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        let sb_rect = ws_ui::sidebar_rect(self.screen, self.disconnected.is_some(), self.sidebar_drawer_cols());
        if sb_rect.width > 0 && inside(sb_rect) {
            let list = ws_ui::sidebar_list_rect(self, sb_rect);
            if inside(list) {
                let entries = ws_ui::sidebar_entries(self);
                let cursor = ws_ui::sidebar_cursor(&entries, &self.sel);
                let i = ws_ui::sidebar_top(cursor, list.height as usize) + (y - list.y) as usize;
                return match entries.get(i) {
                    Some(ws_ui::SidebarEntry::Row(r)) => Hit::Sidebar(r.id().to_string()),
                    _ => Hit::Nothing,
                };
            }
            let panes = ws_ui::sidebar_panes_rect(self, sb_rect);
            if inside(panes)
                && let Some((_, tab)) = self.active()
                && let Some(p) = tab.layout.panes().get((y - panes.y) as usize)
            {
                return Hit::SidebarPane(p.id.clone());
            }
            return Hit::Nothing;
        }
        if inside(a.tabs) {
            if self.active().is_none() {
                return Hit::Nothing;
            }
            let at = x - a.tabs.x;
            if let Some((from, width)) = ws_ui::attention_pill_span(self)
                && at >= from
                && at < from + width
            {
                return Hit::AttentionPill;
            }
            let i = ws_ui::tab_cells(self).iter().position(|&(from, width)| at >= from && at < from + width);
            return i.map_or(Hit::Nothing, Hit::Tab);
        }
        if !inside(self.panes_area) {
            return Hit::Nothing;
        }
        if !self.zoomed()
            && let Some((_, t)) = self.active()
            && let Some(b) = workspace::borders(&t.layout, self.panes_area).into_iter().rev().find(|b| b.contains(x, y))
        {
            return Hit::Border(b);
        }
        for (id, r) in self.pane_rects() {
            if inside(r) {
                let in_border = x > r.x && x + 1 < r.x + r.width && y > r.y && y + 1 < r.y + r.height;
                let cell = in_border.then(|| (x - r.x - 1, y - r.y - 1));
                return Hit::Pane { id, cell };
            }
        }
        Hit::Nothing
    }

    /// The screen of a pane whose program is running, if it asked for mouse reports.
    pub(super) fn mouse_screen(&self, pane: &str) -> Option<&vt100::Screen> {
        let v = self.slots.get(pane)?.view.as_ref().filter(|v| v.ended.is_none())?;
        let s = v.parser.screen();
        (s.mouse_protocol_mode() != vt100::MouseProtocolMode::None).then_some(s)
    }

    /// A pointer event, or `None`. The answer is what to type into a pane's
    /// program: (pane id, bytes). Not while a dialog is open: those are
    /// keyboard only.
    pub fn on_mouse(&mut self, ev: MouseEvent) -> Option<(String, Vec<u8>)> {
        let out = self.mouse(ev);
        self.sync();
        out
    }

    pub(super) fn mouse(&mut self, ev: MouseEvent) -> Option<(String, Vec<u8>)> {
        if self.dialog.is_some() {
            self.drag = None;
            return None;
        }
        let (x, y, mods) = (ev.column, ev.row, ev.modifiers);
        match ev.kind {
            MouseEventKind::Down(button) => {
                self.armed = false;
                self.press(button, mods, x, y)
            }
            MouseEventKind::Drag(button) => self.drag_to(button, mods, x, y),
            MouseEventKind::Up(button) => self.release(button, mods, x, y),
            MouseEventKind::Moved => {
                if self.drag.is_some() {
                    return None;
                }
                let Hit::Pane { id, cell: Some((cx, cy)) } = self.hit_test(x, y) else { return None };
                let s = self.mouse_screen(&id)?;
                if s.mouse_protocol_mode() != vt100::MouseProtocolMode::AnyMotion {
                    return None;
                }
                let bytes = keys::encode_mouse(MouseAct::Move, mods, cx, cy, s.mouse_protocol_encoding())?;
                Some((id, bytes))
            }
            MouseEventKind::ScrollUp => self.wheel(MouseAct::WheelUp, mods, x, y),
            MouseEventKind::ScrollDown => self.wheel(MouseAct::WheelDown, mods, x, y),
            MouseEventKind::ScrollLeft => self.wheel(MouseAct::WheelLeft, mods, x, y),
            MouseEventKind::ScrollRight => self.wheel(MouseAct::WheelRight, mods, x, y),
        }
    }

    pub(super) fn press(&mut self, button: MouseButton, mods: KeyModifiers, x: u16, y: u16) -> Option<(String, Vec<u8>)> {
        self.drag = None;
        let left = button == MouseButton::Left;
        match self.hit_test(x, y) {
            Hit::Sidebar(id) if left => {
                self.sel = id.clone();
                if self.doc.workspace(&id).is_some() {
                    self.open_workspace(&id);
                    self.focus = Focus::Workspace;
                } else {
                    self.focus = Focus::Sidebar;
                    self.toggle_collapse(&id);
                }
            }
            Hit::SidebarPane(id) if left => {
                self.focus = Focus::Workspace;
                self.zoom = None;
                if self.focused_pane().as_deref() != Some(id.as_str()) {
                    self.edit(WsOp::SetFocus { pane: id });
                }
            }
            Hit::Tab(i) if left => {
                self.focus = Focus::Workspace;
                self.go_tab(Some(i), 0);
            }
            Hit::AttentionPill if left => self.open_inbox(),
            Hit::Border(border) if left => {
                let (_, t) = self.active()?;
                let v = if border.dir == Dir::Horizontal { x } else { y };
                let grab = border.at as i32 - v as i32;
                self.drag = Some(Drag::Border { tab: t.id.clone(), border, grab, moved: None });
            }
            Hit::Pane { id, cell } => {
                self.focus = Focus::Workspace;
                if self.focused_pane().as_deref() != Some(id.as_str()) {
                    self.edit(WsOp::SetFocus { pane: id.clone() });
                }
                let (cx, cy) = cell?;
                if left && self.copy_of(&id).is_some() {
                    // Copy mode: the click places the cursor, a drag selects.
                    let (c, s) = self.copy_parts()?;
                    c.point(s, cx, cy, false);
                    self.drag = Some(Drag::Copy(id));
                    return None;
                }
                let s = self.mouse_screen(&id)?;
                let bytes = keys::encode_mouse(MouseAct::Press(button), mods_for(s, mods), cx, cy, s.mouse_protocol_encoding());
                self.drag = Some(Drag::Pane(id.clone()));
                return Some((id, bytes?));
            }
            _ => {}
        }
        None
    }

    /// Pointer cell inside the pane's inner area, whether or not the pointer is.
    pub(super) fn clamp_to(&self, pane: &str, x: u16, y: u16) -> Option<(u16, u16)> {
        let (_, r) = self.pane_rects().into_iter().find(|(id, _)| id == pane)?;
        let (w, h) = Self::inner(r);
        Some((x.saturating_sub(r.x + 1).min(w - 1), y.saturating_sub(r.y + 1).min(h - 1)))
    }

    pub(super) fn drag_to(&mut self, button: MouseButton, mods: KeyModifiers, x: u16, y: u16) -> Option<(String, Vec<u8>)> {
        match self.drag.as_ref()? {
            Drag::Copy(id) => {
                let id = id.clone();
                let (_, r) = self.pane_rects().into_iter().find(|(p, _)| *p == id)?;
                let (cx, cy) = self.clamp_to(&id, x, y)?;
                let (c, s) = self.copy_parts()?;
                // Past the top or bottom edge: scroll that way, a line a move.
                if y <= r.y {
                    c.scroll(s, -1);
                } else if y + 1 >= r.y + r.height {
                    c.scroll(s, 1);
                }
                c.point(s, cx, cy, true);
                None
            }
            Drag::Pane(id) => {
                let id = id.clone();
                let (cx, cy) = self.clamp_to(&id, x, y)?;
                let s = self.mouse_screen(&id)?;
                if !matches!(s.mouse_protocol_mode(), vt100::MouseProtocolMode::ButtonMotion | vt100::MouseProtocolMode::AnyMotion) {
                    return None;
                }
                let bytes = keys::encode_mouse(MouseAct::Drag(button), mods, cx, cy, s.mouse_protocol_encoding())?;
                Some((id, bytes))
            }
            Drag::Border { tab, border, grab, .. } => {
                let (tab, border) = (tab.clone(), border.clone());
                let v = if border.dir == Dir::Horizontal { x } else { y };
                let pointer = (v as i32 + grab).max(0) as u16;
                let (_, t) = self.doc.tab(&tab)?;
                let sizes = workspace::drag_sizes(&t.layout, &border, pointer)?;
                let op = WsOp::SetSizes { tab, path: border.path.clone(), sizes: sizes.clone() };
                if workspace::apply(&mut self.doc, &op).is_ok()
                    && let Some(Drag::Border { moved, .. }) = &mut self.drag
                {
                    *moved = Some(sizes);
                }
                None
            }
        }
    }

    pub(super) fn release(&mut self, button: MouseButton, mods: KeyModifiers, x: u16, y: u16) -> Option<(String, Vec<u8>)> {
        match self.drag.take()? {
            Drag::Copy(_) => None,
            Drag::Pane(id) => {
                let (cx, cy) = self.clamp_to(&id, x, y)?;
                let s = self.mouse_screen(&id)?;
                if s.mouse_protocol_mode() == vt100::MouseProtocolMode::Press {
                    return None;
                }
                let bytes = keys::encode_mouse(MouseAct::Release(button), mods, cx, cy, s.mouse_protocol_encoding())?;
                Some((id, bytes))
            }
            Drag::Border { tab, border, moved, .. } => {
                // One document write for the whole drag.
                if let Some(sizes) = moved {
                    self.actions.push(Action::Update(vec![WsOp::SetSizes { tab, path: border.path, sizes }]));
                }
                None
            }
        }
    }

    /// The wheel: a program with mouse reporting gets it, a full-screen one
    /// without gets arrow keys, the sidebar moves its cursor.
    pub(super) fn wheel(&mut self, act: MouseAct, mods: KeyModifiers, x: u16, y: u16) -> Option<(String, Vec<u8>)> {
        let sb = ws_ui::sidebar_rect(self.screen, self.disconnected.is_some(), self.sidebar_drawer_cols());
        if sb.width > 0 && x >= sb.x && x < sb.x + sb.width && y >= sb.y && y < sb.y + sb.height {
            match act {
                MouseAct::WheelUp => self.move_sel(-1),
                MouseAct::WheelDown => self.move_sel(1),
                _ => {}
            }
            return None;
        }
        match self.hit_test(x, y) {
            Hit::Pane { id, cell: Some((cx, cy)) } => {
                let by = match act {
                    MouseAct::WheelUp => -(WHEEL_LINES as isize),
                    MouseAct::WheelDown => WHEEL_LINES as isize,
                    _ => 0,
                };
                if by != 0 && self.copy_of(&id).is_some() {
                    let (c, s) = self.copy_parts()?;
                    let step = c.scroll(s, by);
                    self.do_copy(step);
                    return None;
                }
                if let Some(s) = self.mouse_screen(&id) {
                    let bytes = keys::encode_mouse(act, mods, cx, cy, s.mouse_protocol_encoding())?;
                    return Some((id, bytes));
                }
                let v = self.slots.get(&id)?.view.as_ref().filter(|v| v.ended.is_none())?;
                let s = v.parser.screen();
                if !s.alternate_screen() {
                    // A plain screen: up into its history, in copy mode.
                    if by >= 0 || s.scrollback_len() == 0 {
                        return None;
                    }
                    self.focus = Focus::Workspace;
                    if self.focused_pane().as_deref() != Some(id.as_str()) {
                        self.edit(WsOp::SetFocus { pane: id.clone() });
                    }
                    if self.enter_copy(&id) {
                        let (c, s) = self.copy_parts()?;
                        c.from_wheel = true;
                        let step = c.scroll(s, by);
                        self.do_copy(step);
                    }
                    return None;
                }
                let code = match act {
                    MouseAct::WheelUp => KeyCode::Up,
                    MouseAct::WheelDown => KeyCode::Down,
                    _ => return None,
                };
                let arrow = keys::encode(KeyEvent::new(code, KeyModifiers::NONE), s.application_cursor())?;
                Some((id, arrow.repeat(WHEEL_LINES)))
            }
            _ => None,
        }
    }
}
