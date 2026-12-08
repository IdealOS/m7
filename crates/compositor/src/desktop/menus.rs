//! Selects, context menus and the actions menu.

use super::*;

impl Desktop {
    pub(super) fn options(&self, node: NodeId) -> Vec<String> {
        self.prop(node, "options")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default()
    }

    pub(super) fn choose_option(&mut self, node: NodeId, value: String) {
        if self.prop(node, "value").and_then(Value::as_str) != Some(value.as_str()) {
            self.set(node, json!({"value": value.clone()}));
            self.event(node, "change", json!(value));
        }
    }

    pub(super) fn open_select(&mut self, node: NodeId, rect: Rect) {
        let options = self.options(node);
        let current = self.prop(node, "value").and_then(Value::as_str).map(str::to_owned);
        let highlight = current.and_then(|c| options.iter().position(|o| *o == c)).unwrap_or(0);
        let at = Rect { x: rect.x, y: rect.y + rect.h + 2.0, w: rect.w.max(140.0), h: 0.0 };
        self.open_menu(options.clone(), options, highlight, at, MenuFor::Select(node));
    }

    /// A secondary click: the context menu of the node under the pointer that has
    /// one (`context_menu`, the innermost if several do), opened at the pointer.
    /// On a row of a selectable list that isn't selected, it selects that row
    /// first, so the menu acts on what was clicked; on a selected row it keeps
    /// the selection, so the menu acts on all of it.
    pub(super) fn secondary_press(&mut self) -> Effect {
        let (x, y) = self.seat.cursor();
        self.close_menu();
        let Some(window) = self.wm.window_at(&self.scene, x, y) else {
            // On the desktop (below the top bar): the Apps menu, at the pointer.
            if y >= shell::BAR_HEIGHT {
                self.list_apps(Some((x, y)));
            }
            return Effect::default();
        };
        self.scene.raise(window);
        self.restack();
        let root = self.dialog_in(window).unwrap_or(window);
        let Some(node) = self.scene.hit(root, x, y, |id| !self.context_items(id).is_empty()) else {
            return Effect::default();
        };
        if let Some((list, Some(row))) = self.selectable_at(root, x, y)
            && self.is_within(list, node)
            && let Some((s, count, mode)) = self.list_selection(list)
            && !selection::contains(&s.ranges, row)
        {
            self.set_focus(Some(list));
            self.set_selection(list, s.click(Some(row), count, mode, selection::Click::default()), false);
        }
        let items = self.context_items(node);
        self.open_menu(items.clone(), items, 0, Rect { x, y, w: 0.0, h: 0.0 }, MenuFor::Context(node));
        self.drag = Some(Drag::Menu { from: (x, y) });
        Effect::default()
    }

    /// Node `id`'s context menu items.
    pub(super) fn context_items(&self, id: NodeId) -> Vec<String> {
        self.prop(id, "context_menu")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// Whether `id` is `ancestor` or inside it.
    pub(super) fn is_within(&self, mut id: NodeId, ancestor: NodeId) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.scene.parent(id) {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// Open a menu widget's list of actions under it.
    pub(super) fn open_actions(&mut self, node: NodeId, rect: Rect) {
        let options = self.options(node);
        let at = Rect { x: rect.x, y: rect.y + rect.h + 2.0, w: rect.w.max(140.0), h: 0.0 };
        self.open_menu(options.clone(), options, 0, at, MenuFor::Menu(node));
    }

    /// Open window `window`'s app menu under its button: About, then the app's
    /// own items.
    pub(super) fn open_app_menu(&mut self, window: u64) {
        let Some(rect) =
            self.apps.menu_button(window).and_then(|b| self.scene.screen_rects().get(&b).map(|r| r.0))
        else {
            return;
        };
        let mut labels = vec!["About".to_owned()];
        let mut values = vec![ABOUT_ITEM.to_owned()];
        let items = self.apps.menu_items(&self.scene, window);
        labels.extend(items.iter().cloned());
        values.extend(items);
        // Its right edge under the button's, as the button is at the window's.
        let at = Rect { x: rect.x + rect.w - 180.0, y: rect.y + rect.h + 2.0, w: 180.0, h: 0.0 };
        self.open_menu(labels, values, 0, at, MenuFor::App(window));
    }

    /// Show window `window`'s app's About: its name and version, from its
    /// installed App document (which has its package.json's version).
    pub(super) fn about(&mut self, window: u64) {
        match self.apps.app_of_window(window) {
            Some(app) => {
                let params = json!({"type": "App", "where": {"id": app.clone()}, "limit": 1});
                self.request(Some(Pending::About { window, app }), "db", "query", params);
            }
            None => {
                let name = self.window_title(window).unwrap_or_default();
                self.ask(Ask::About { name, app: None, version: None });
            }
        }
    }

    /// Window `window`'s title.
    pub(super) fn window_title(&self, window: u64) -> Option<String> {
        let frame = self.apps.frame_of(window)?;
        self.prop(frame, "title").and_then(Value::as_str).map(str::to_owned)
    }

    pub(super) fn open_menu(
        &mut self,
        labels: Vec<String>,
        values: Vec<String>,
        highlight: usize,
        at: Rect,
        purpose: MenuFor,
    ) {
        self.close_menu();
        if labels.is_empty() {
            return;
        }
        // As wide as its longest option, and moved left if that would leave the screen.
        let font = crate::draw::text_font(
            &self.scene.style(ROOT),
            &Props::from_iter([("size".to_owned(), json!(MENU_TEXT))]),
        );
        let longest = labels.iter().map(|l| self.layout.text_width(l, &font)).fold(0.0, f32::max);
        let w = at.w.max(longest + 2.0 * MENU_PAD);
        let (screen_w, screen_h) = self.seat.bounds();
        let x = if at.x + w > screen_w { (screen_w - w).max(0.0) } else { at.x };
        let h = labels.len() as f32 * ROW + 8.0;
        let y = if at.y + h > screen_h { (screen_h - h).max(0.0) } else { at.y };
        let rect = Rect { x, y, w, h };
        self.menu = Some(Menu { labels, values, highlight, rect, purpose });
        self.draw_menu();
        self.fade_in(MENU);
    }

    pub(super) fn draw_menu(&mut self) {
        let Some(m) = &self.menu else { return };
        let (rect, highlight) = (m.rect, m.highlight);
        let labels = m.labels.clone();
        self.scene.apply(SceneOp::Destroy { id: MENU });
        let mut ops = vec![
            // `_menu`: it casts a shadow (`Scene::cast_shadow`); apps can't set `_` props.
            create(
                MENU,
                NodeKind::Group,
                json!({"x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h, "_menu": true}),
            ),
            create(
                MENU + 1,
                NodeKind::Rect,
                json!({"w": rect.w, "h": rect.h, "color": "$surface", "radius": theme::radius::M, "border_color": "$border", "border_width": 1}),
            ),
            create(
                MENU + 2,
                NodeKind::Rect,
                json!({"x": 4, "y": 4.0 + highlight as f32 * ROW, "w": rect.w - 8.0, "h": ROW, "color": "$selection", "radius": theme::radius::S,
                       "transition": {"y": 80}}),
            ),
            insert(MENU, MENU + 1),
            insert(MENU, MENU + 2),
            insert(ROOT, MENU),
        ];
        for (i, label) in labels.iter().enumerate() {
            let id = MENU + 10 + i as NodeId;
            ops.push(create(id, NodeKind::Text, json!({"x": MENU_PAD, "y": 4.0 + i as f32 * ROW + 5.0, "w": rect.w - 2.0 * MENU_PAD, "h": 18, "text": label, "size": MENU_TEXT, "color": "$text"})));
            ops.push(insert(MENU, id));
        }
        self.scene.apply_all(ops);
    }

    pub(super) fn close_menu(&mut self) {
        if self.menu.take().is_some() {
            self.scene.apply(SceneOp::Destroy { id: MENU });
        }
    }

    pub(super) fn menu_press(&mut self, x: f32, y: f32) {
        let Some(m) = &self.menu else { return };
        if !m.rect.contains(x, y) {
            self.close_menu();
            return;
        }
        let i = ((y - m.rect.y - 4.0) / ROW).floor().max(0.0) as usize;
        if i < m.values.len() {
            self.menu.as_mut().expect("open").highlight = i;
            self.choose_menu();
        }
    }

    pub(super) fn menu_key(&mut self, key: Key) {
        let Some(m) = &mut self.menu else { return };
        match key {
            Key::Up => m.highlight = m.highlight.saturating_sub(1),
            Key::Down => m.highlight = (m.highlight + 1).min(m.values.len() - 1),
            Key::Enter | Key::Char(' ') => return self.choose_menu(),
            Key::Escape => return self.close_menu(),
            _ => return,
        }
        self.draw_menu();
    }

    pub(super) fn choose_menu(&mut self) {
        let Some(m) = self.menu.take() else { return };
        self.scene.apply(SceneOp::Destroy { id: MENU });
        let Some(value) = m.values.get(m.highlight).cloned() else { return };
        match m.purpose {
            MenuFor::Select(node) => self.choose_option(node, value),
            MenuFor::Menu(node) => self.event(node, "choose", json!(value)),
            MenuFor::Context(node) => self.event(node, "context", json!(value)),
            MenuFor::Launcher if value == SLEEP_ITEM => self.sleep(),
            MenuFor::Launcher if value == SHUT_DOWN_ITEM => self.ask(Ask::ShutDown),
            MenuFor::Launcher => self.request(None, "session", "launch", json!({"app": value})),
            MenuFor::App(window) if value == ABOUT_ITEM => self.about(window),
            MenuFor::App(window) => {
                let reply = self.apps.menu_chosen(window, &value);
                self.send(reply);
            }
        }
    }
}
