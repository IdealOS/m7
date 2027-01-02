//! Selects, context menus and the actions menu. An item that's an action (see
//! `actions`) has its keys beside it.

use protocol::keymap::Action;

use super::*;
use crate::apps::{MenuItem, menu_prop};

/// The start of the value of an item that can't act now (drawn dimmed, and
/// choosing it does nothing); the action it is follows, if it's one. Other items'
/// values are app items' labels, so it starts with a character none of those can.
pub(super) const DISABLED_ITEM: &str = "\u{0}off:";
/// The start of the value of an item an app has for a mark (`mark_menu`), which its label follows.
const MARK_ITEM: &str = "\u{0}mark:";
/// The value of the item that's there until those come.
const MARK_WAITS: &str = "\u{0}off:mark";
/// The most items an app may have for a mark.
const MOST_MARK_ITEMS: usize = 20;
/// The start of the value of an item that's an action; its id follows.
const ACTION_ITEM: &str = "\u{0}do:";

/// The value of the item for `action`.
pub(super) fn action_item(action: &Action, enabled: bool) -> String {
    format!("{}{action}", if enabled { ACTION_ITEM } else { DISABLED_ITEM })
}

/// The action that the item with `value` is, whether or not it can act now.
fn item_action(value: &str) -> Option<Action> {
    value.strip_prefix(ACTION_ITEM).or_else(|| value.strip_prefix(DISABLED_ITEM))?.parse().ok()
}

impl Desktop {
    pub(super) fn options(&self, node: NodeId) -> Vec<String> {
        self.prop(node, "options")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str))
            .map(|a| a.filter(|o| !o.starts_with('\0')).map(str::to_owned).collect())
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
    /// A node with no menu that listens for `secondary`, on top of any that has
    /// one, hears the click instead, and where it was.
    pub(super) fn secondary_press(&mut self) -> Effect {
        let (x, y) = self.seat.cursor();
        self.close_menu();
        let Some(window) = self.wm.window_at(&self.scene, x, y) else {
            // On the desktop (below the top bar): the Apps menu, at the pointer.
            if y >= shell::BAR_HEIGHT {
                self.list_apps(Some((x, y)));
                // A pie menu's slice can be chosen in one stroke: pressed, moved
                // toward it and let go.
                if self.pie_menu {
                    self.drag = Some(Drag::Menu { from: (x, y) });
                }
            }
            return Effect::default();
        };
        self.scene.raise(window);
        self.restack();
        let root = self.dialog_in(window).unwrap_or(window);
        let has_menu = |id| !menu_prop(self.prop(id, "context_menu")).is_empty();
        let hit = self.scene.hit(root, x, y, |id| has_menu(id) || self.apps.listens_for_secondary(id));
        let context = hit.filter(|&id| has_menu(id));
        // On text (a text field or area, a terminal, a web page, or read-only
        // text with something selected): its Edit commands first, acting where
        // the click was, so it takes the focus.
        let editable = self.scene.hit(root, x, y, |id| match self.kind(id) {
            Some(NodeKind::TextField | NodeKind::TextArea | NodeKind::Terminal) => true,
            Some(NodeKind::Surface) => self.web_surface(id),
            _ => false,
        });
        let reading = self.focus.filter(|&f| {
            self.has_read_selection(f)
                && self.scene.screen_rects().get(&f).is_some_and(|r| r.0.contains(x, y))
        });
        if let Some(text) = editable.or(reading)
            && let Some(cmds) = self.text_edit_cmds(text)
        {
            if self.focus != Some(text) {
                self.set_focus(Some(text));
            }
            // On a mark, what its app says can be done about it comes first. The app
            // hears which one, and the menu fills in when it answers.
            let mark = self.mark_at(text, x, y);
            let mut items: Items = Vec::new();
            if let Some(Mark { node, from, to }) = mark {
                self.edit(node, |e| {
                    e.select_range(from, to);
                    None
                });
                self.event(node, "mark", json!([from, to]));
                items.push(("One moment\u{2026}".to_owned(), MARK_WAITS.to_owned()));
            }
            items.extend(self.edit_items(cmds));
            items.extend(context.map(|n| self.context_items(n)).unwrap_or_default());
            let (labels, values) = items.into_iter().unzip();
            let at = Rect { x, y, w: 0.0, h: 0.0 };
            self.open_menu(labels, values, 0, at, MenuFor::Edit { context, mark });
            self.drag = Some(Drag::Menu { from: (x, y) });
            return Effect::default();
        }
        let Some(node) = context else {
            if let Some(node) = hit
                && let Some(r) = self.scene.screen_rects().get(&node).map(|r| r.0)
            {
                let (x, y) = self.local(node, x, y);
                self.event(node, "secondary", json!({"x": x - r.x, "y": y - r.y, "w": r.w, "h": r.h}));
            }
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
        let (labels, values) = self.context_items(node).into_iter().unzip();
        self.open_menu(labels, values, 0, Rect { x, y, w: 0.0, h: 0.0 }, MenuFor::Context(node));
        self.drag = Some(Drag::Menu { from: (x, y) });
        Effect::default()
    }

    /// Node `id`'s context menu items.
    pub(super) fn context_items(&self, id: NodeId) -> Items {
        self.app_items(menu_prop(self.prop(id, "context_menu")))
    }

    /// An app's menu items as (label, value): a label is its own value, and an
    /// action is dimmed where it can't be done now.
    fn app_items(&self, items: Vec<MenuItem>) -> Items {
        items
            .into_iter()
            .map(|item| match item {
                MenuItem::Label(label) => (label.clone(), label),
                MenuItem::Action { action } => self.app_item(&action),
            })
            .collect()
    }

    fn app_item(&self, action: &Action) -> (String, String) {
        let here = self.declared(action).map(|(_, a)| a);
        let edit = match action {
            Action::Standard(a) => EditCmd::of(*a),
            _ => None,
        };
        let code = match action {
            Action::Standard(a) if a.kind() == protocol::keymap::ActionKind::Edit => edit.is_none(),
            _ => false,
        };
        let enabled = match edit {
            Some(cmd) => self.edit_enabled(cmd),
            None if *action == Action::Standard(protocol::keymap::Standard::ToggleCheckbox) => {
                self.task_focus().is_some()
            }
            None if code => self.code_focus().is_some(),
            None => here.as_ref().is_some_and(|a| a.enabled && !a.held),
        };
        // Behind an open dialog it can't act, but it's still called what it is.
        let behind = || {
            let window = self.apps.window_of(self.top_window()?)?;
            self.declared_on(self.apps.content_of(window)?, action)
        };
        let label = match (here.or_else(behind), action) {
            (Some(a), _) => a.label().to_owned(),
            (None, action) => edit.map_or_else(|| action.label(), |cmd| self.edit_label(cmd).to_owned()),
        };
        (label, action_item(action, enabled))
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

    /// Open window `window`'s app menu under its button: About, Edit (a
    /// submenu of the Edit commands, acting where the focus is), then the
    /// app's own items.
    pub(super) fn open_app_menu(&mut self, window: u64) {
        let Some(rect) =
            self.apps.menu_button(window).and_then(|b| self.scene.screen_rects().get(&b).map(|r| r.0))
        else {
            return;
        };
        let mut labels = vec!["About".to_owned(), "Edit".to_owned()];
        let mut values = vec![ABOUT_ITEM.to_owned(), DISABLED_ITEM.to_owned()];
        let mut subs = vec![Vec::new(), self.edit_items(&EditCmd::ALL)];
        for (label, value) in self.app_items(self.apps.menu_items(&self.scene, window)) {
            subs.push(Vec::new());
            labels.push(label);
            values.push(value);
        }
        // Its right edge under the button's, as the button is at the window's.
        let at = Rect { x: rect.x + rect.w - 180.0, y: rect.y + rect.h + 2.0, w: 180.0, h: 0.0 };
        self.open_menu_with(labels, values, subs, 0, at, MenuFor::App(window));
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
        let subs = vec![Vec::new(); labels.len()];
        self.open_menu_with(labels, values, subs, highlight, at, purpose);
    }

    /// Open a menu whose items may have submenus (`subs`, each item's, empty for
    /// a plain item), which open beside it.
    pub(super) fn open_menu_with(
        &mut self,
        labels: Vec<String>,
        values: Vec<String>,
        subs: Vec<Items>,
        highlight: usize,
        at: Rect,
        purpose: MenuFor,
    ) {
        self.close_menu();
        if labels.is_empty() {
            return;
        }
        let keys = self.item_keys(&values);
        let w = self.menu_width(&labels, &keys, at.w, subs.iter().any(|s| !s.is_empty()));
        // An app menu's right edge stays under its button's, however wide it is.
        let x = if matches!(purpose, MenuFor::App(_)) { at.x + at.w - w } else { at.x };
        let rect = self.fit_menu(x.max(0.0), at.y, w, labels.len());
        self.menu = Some(Menu { labels, values, subs, highlight, rect, purpose, sub: None, pie: None });
        self.draw_menu();
        self.fade_in(MENU);
    }

    /// The keys shown beside each item: those of the action it is, if it has any.
    fn item_keys(&self, values: &[String]) -> Vec<Option<String>> {
        values.iter().map(|v| self.keys_of(&item_action(v)?)).collect()
    }

    /// How wide a menu of `labels` is: as wide as its longest, at least `min`,
    /// with room for `keys` and for a chevron if some items have submenus.
    pub(super) fn menu_width(
        &mut self,
        labels: &[String],
        keys: &[Option<String>],
        min: f32,
        chevrons: bool,
    ) -> f32 {
        let font = crate::draw::text_font(
            &self.scene.style(ROOT),
            &Props::from_iter([("size".to_owned(), json!(MENU_TEXT))]),
        );
        let longest = labels.iter().map(|l| self.layout.text_width(l, &font)).fold(0.0, f32::max);
        let shown = keys.iter().flatten();
        let key = shown.map(|k| self.layout.text_width(k, &font) + KEY_GAP).fold(0.0, f32::max);
        let chevron = if chevrons { CHEVRON } else { 0.0 };
        min.max((longest + key.max(chevron) + 2.0 * MENU_PAD).ceil())
    }

    /// Where a menu `w` wide of `rows` items opens at (`x`, `y`): moved left or up
    /// if it would leave the screen.
    pub(super) fn fit_menu(&self, x: f32, y: f32, w: f32, rows: usize) -> Rect {
        let (screen_w, screen_h) = self.seat.bounds();
        let x = if x + w > screen_w { (screen_w - w).max(0.0) } else { x };
        let h = rows as f32 * ROW + 8.0;
        let y = if y + h > screen_h { (screen_h - h).max(0.0) } else { y };
        Rect { x, y, w, h }
    }

    /// Open item `of`'s submenu beside it (to the right, or the left where
    /// there's no room), closing any other. `active` gives it the arrow keys.
    fn open_submenu(&mut self, of: usize, active: bool) {
        let Some(m) = &self.menu else { return };
        let items = m.subs.get(of).cloned().unwrap_or_default();
        if items.is_empty() {
            return;
        }
        let parent = m.rect;
        let (labels, values): (Vec<String>, Vec<String>) = items.into_iter().unzip();
        let keys = self.item_keys(&values);
        let w = self.menu_width(&labels, &keys, 160.0, false);
        let (screen_w, _) = self.seat.bounds();
        let right = parent.x + parent.w - 4.0;
        let x = if right + w <= screen_w { right } else { (parent.x - w + 4.0).max(0.0) };
        // Its first item level with the item it belongs to.
        let rect = self.fit_menu(x, parent.y + of as f32 * ROW, w, labels.len());
        let m = self.menu.as_mut().expect("open");
        m.sub = Some(Submenu { of, labels, values, highlight: 0, rect, active });
        self.draw_menu();
        self.fade_in(SUBMENU);
    }

    pub(super) fn close_submenu(&mut self) {
        if let Some(m) = &mut self.menu
            && m.sub.take().is_some()
        {
            self.scene.apply(SceneOp::Destroy { id: SUBMENU });
        }
    }

    /// Whether (`x`, `y`) is on the open menu or its submenu.
    pub(super) fn menu_contains(&self, x: f32, y: f32) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|m| m.rect.contains(x, y) || m.sub.as_ref().is_some_and(|s| s.rect.contains(x, y)))
    }

    pub(super) fn draw_menu(&mut self) {
        let Some(m) = &self.menu else { return };
        if m.pie.is_some() {
            return self.draw_pie();
        }
        let chevrons: Vec<bool> = m.subs.iter().map(|s| !s.is_empty()).collect();
        // An item with a submenu is never dimmed: it opens the submenu.
        let dims: Vec<bool> =
            m.values.iter().zip(&chevrons).map(|(v, &sub)| v.starts_with(DISABLED_ITEM) && !sub).collect();
        let keys = self.item_keys(&m.values);
        let mut ops = menu_ops(MENU, m.rect, &m.labels, &keys, &chevrons, &dims, m.highlight);
        if let Some(s) = &m.sub {
            let dims: Vec<bool> = s.values.iter().map(|v| v.starts_with(DISABLED_ITEM)).collect();
            let keys = self.item_keys(&s.values);
            ops.extend(menu_ops(SUBMENU, s.rect, &s.labels, &keys, &[], &dims, s.highlight));
        }
        self.scene.apply(SceneOp::Destroy { id: MENU });
        self.scene.apply(SceneOp::Destroy { id: SUBMENU });
        self.scene.apply_all(ops);
    }

    /// Draw the open menu's actions again if what their app says of them has
    /// changed. (A secondary click on a list's row selects it first, and what can be
    /// done to that row comes after the menu has opened.)
    pub(super) fn refresh_menu(&mut self) {
        let Some(m) = &self.menu else { return };
        let fresh = |values: &[String]| -> Vec<Option<(String, String)>> {
            values.iter().map(|v| Some(self.app_item(&item_action(v)?))).collect()
        };
        let (menu, sub) = (fresh(&m.values), m.sub.as_ref().map(|s| fresh(&s.values)).unwrap_or_default());
        let update = |fresh: Vec<Option<(String, String)>>, labels: &mut [String], values: &mut [String]| {
            let mut changed = false;
            for (i, (label, value)) in fresh.into_iter().enumerate().filter_map(|(i, f)| Some((i, f?))) {
                changed |= labels[i] != label || values[i] != value;
                labels[i] = label;
                values[i] = value;
            }
            changed
        };
        let m = self.menu.as_mut().expect("open");
        let mut changed = update(menu, &mut m.labels, &mut m.values);
        if let Some(s) = &mut m.sub {
            changed |= update(sub, &mut s.labels, &mut s.values);
        }
        if changed {
            self.draw_menu();
        }
    }

    /// Whether a menu, or a select's or an emoji list, is open.
    pub fn menu_is_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Put the items an app has for the mark the open menu is on (`mark_menu`,
    /// `{at, items}`) in the menu, if they've come: over the rest, where the
    /// pointer is.
    pub(super) fn fill_mark_menu(&mut self) {
        let Some(Menu { purpose: MenuFor::Edit { mark: Some(mark), .. }, values, .. }) = &self.menu else {
            return;
        };
        if values.first().map(String::as_str) != Some(MARK_WAITS) {
            return;
        }
        let Some(answer) = self.prop(mark.node, "mark_menu") else { return };
        if answer.get("at") != Some(&json!([mark.from, mark.to])) {
            return;
        }
        let given = answer.get("items").and_then(Value::as_array).into_iter().flatten();
        let items: Vec<String> =
            given.filter_map(Value::as_str).take(MOST_MARK_ITEMS).map(str::to_owned).collect();
        let mut menu = self.menu.take().expect("open");
        let n = items.len();
        menu.values.splice(..1, items.iter().map(|i| format!("{MARK_ITEM}{i}")));
        menu.labels.splice(..1, items);
        menu.subs.splice(..1, vec![Vec::new(); n]);
        // What's highlighted stays so: the first item, unless it's further down.
        menu.highlight = if menu.highlight == 0 { 0 } else { menu.highlight + n - 1 };
        let keys = self.item_keys(&menu.values);
        let w = self.menu_width(&menu.labels, &keys, 0.0, false);
        menu.rect = self.fit_menu(menu.rect.x, menu.rect.y, w, menu.labels.len());
        self.menu = Some(menu);
        self.draw_menu();
    }

    pub(super) fn close_menu(&mut self) {
        if self.menu.take().is_some() {
            self.scene.apply(SceneOp::Destroy { id: MENU });
            self.scene.apply(SceneOp::Destroy { id: SUBMENU });
        }
    }

    /// The pointer moved to (`x`, `y`) with a menu open: the item under it is the
    /// highlighted one (the highlight glides there), and an item with a submenu
    /// opens it.
    pub(super) fn menu_hover(&mut self, x: f32, y: f32) {
        if self.menu.as_ref().is_some_and(|m| m.pie.is_some()) {
            return self.pie_hover(x, y);
        }
        let Some(m) = &mut self.menu else { return };
        if let Some(s) = &mut m.sub
            && s.rect.contains(x, y)
        {
            s.active = true;
            let i = ((y - s.rect.y - 4.0) / ROW).floor();
            if i >= 0.0 && (i as usize) < s.values.len() && i as usize != s.highlight {
                s.highlight = i as usize;
                self.set(SUBMENU + 2, json!({"y": 4.0 + i * ROW}));
            }
            return;
        }
        let i = ((y - m.rect.y - 4.0) / ROW).floor();
        if !m.rect.contains(x, y) || i < 0.0 || i as usize >= m.values.len() {
            return;
        }
        let i = i as usize;
        if i != m.highlight {
            m.highlight = i;
            self.set(MENU + 2, json!({"y": 4.0 + i as f32 * ROW}));
        }
        let m = self.menu.as_mut().expect("open");
        match &mut m.sub {
            Some(s) if s.of == i => s.active = false,
            _ if !m.subs[i].is_empty() => self.open_submenu(i, false),
            Some(_) => self.close_submenu(),
            None => {}
        }
    }

    pub(super) fn menu_press(&mut self, x: f32, y: f32) {
        if self.menu.as_ref().is_some_and(|m| m.pie.is_some()) {
            return self.pie_press(x, y);
        }
        let Some(m) = &mut self.menu else { return };
        if let Some(s) = &mut m.sub
            && s.rect.contains(x, y)
        {
            let i = ((y - s.rect.y - 4.0) / ROW).floor().max(0.0) as usize;
            if i < s.values.len() {
                s.highlight = i;
                s.active = true;
                self.choose_menu();
            }
            return;
        }
        if !m.rect.contains(x, y) {
            self.close_menu();
            return;
        }
        let i = ((y - m.rect.y - 4.0) / ROW).floor().max(0.0) as usize;
        if i < m.values.len() {
            m.highlight = i;
            if m.subs[i].is_empty() {
                self.choose_menu();
            } else if m.sub.as_ref().is_none_or(|s| s.of != i) {
                self.open_submenu(i, false);
            }
        }
    }

    pub(super) fn menu_key(&mut self, key: Key) {
        if self.menu.as_ref().is_some_and(|m| m.pie.is_some()) {
            return self.pie_key(key);
        }
        let Some(m) = &mut self.menu else { return };
        if let Some(s) = m.sub.as_mut().filter(|s| s.active) {
            match key {
                Key::Up => s.highlight = s.highlight.saturating_sub(1),
                Key::Down => s.highlight = (s.highlight + 1).min(s.values.len() - 1),
                Key::Enter | Key::Char(' ') => return self.choose_menu(),
                Key::Left | Key::Escape => return self.close_submenu(),
                _ => return,
            }
            return self.draw_menu();
        }
        let has_sub = !m.subs[m.highlight].is_empty();
        match key {
            Key::Up => m.highlight = m.highlight.saturating_sub(1),
            Key::Down => m.highlight = (m.highlight + 1).min(m.values.len() - 1),
            Key::Right | Key::Enter | Key::Char(' ') if has_sub => {
                let of = m.highlight;
                return self.open_submenu(of, true);
            }
            Key::Enter | Key::Char(' ') => return self.choose_menu(),
            Key::Escape => return self.close_menu(),
            _ => return,
        }
        // Moving off an item closes its submenu.
        if m.sub.take().is_some() {
            self.scene.apply(SceneOp::Destroy { id: SUBMENU });
        }
        self.draw_menu();
    }

    /// Choose the highlighted item: the open submenu's, if the keys or the
    /// pointer are in it, or else the menu's own.
    pub(super) fn choose_menu(&mut self) {
        let Some(m) = self.menu.take() else { return };
        self.scene.apply(SceneOp::Destroy { id: MENU });
        self.scene.apply(SceneOp::Destroy { id: SUBMENU });
        let value = match &m.sub {
            Some(s) if s.active => s.values.get(s.highlight).cloned(),
            _ => m.values.get(m.highlight).cloned(),
        };
        let Some(value) = value else { return };
        if value.starts_with(DISABLED_ITEM) {
            return;
        }
        if let Some(action) = item_action(&value) {
            match action {
                Action::Standard(a) if let Some(cmd) = EditCmd::of(a) => self.edit_command(cmd),
                _ => {
                    self.act(&action);
                }
            }
            return;
        }
        match m.purpose {
            MenuFor::Select(node) => self.choose_option(node, value),
            MenuFor::Menu(node) => self.event(node, "choose", json!(value)),
            MenuFor::Context(node) => self.event(node, "context", json!(value)),
            MenuFor::Emoji(node) => self.put_emoji(node, &value),
            MenuFor::Edit { mark: Some(m), .. } if let Some(item) = value.strip_prefix(MARK_ITEM) => {
                self.event(m.node, "mark_menu", json!({"at": [m.from, m.to], "item": item}));
            }
            MenuFor::Edit { context: Some(node), .. } => self.event(node, "context", json!(value)),
            MenuFor::Edit { context: None, .. } => {}
            MenuFor::Launcher { .. } if value == SCREENSHOT_ITEM => self.choose_shot(),
            MenuFor::Launcher { .. } if value == RECORD_ITEM => self.choose_recording(),
            MenuFor::Launcher { .. } if value == SLEEP_ITEM => self.sleep_machine(),
            MenuFor::Launcher { .. } if value == RESTART_ITEM => self.ask(Ask::Restart),
            MenuFor::Launcher { .. } if value == SHUT_DOWN_ITEM => self.ask(Ask::ShutDown),
            MenuFor::Launcher { .. } if value.starts_with(CATEGORY_ITEM) => {}
            MenuFor::Launcher { at } if let Some((app, kind)) = widget_of_item(&value) => {
                let (app, kind) = (app.to_owned(), kind.to_owned());
                self.place_widget(&app, &kind, at);
            }
            MenuFor::Launcher { .. } => self.request(None, "session", "launch", json!({"app": value})),
            MenuFor::App(window) if value == ABOUT_ITEM => self.about(window),
            MenuFor::App(window) => {
                let reply = self.apps.menu_chosen(window, &value);
                self.send(reply);
            }
        }
    }
}

/// Room at a menu item's end for the chevron that marks a submenu.
const CHEVRON: f32 = 20.0;
/// Between an item's label and its keys, at least.
const KEY_GAP: f32 = 28.0;

/// The scene ops that draw a menu at `root`: its background, the highlight on
/// item `highlight`, and each of `labels`, with its `keys` at the right if it has
/// any, a chevron where `chevrons` says the item has a submenu, dimmed where `dims` says it can't act now.
fn menu_ops(
    root: NodeId,
    rect: Rect,
    labels: &[String],
    keys: &[Option<String>],
    chevrons: &[bool],
    dims: &[bool],
    highlight: usize,
) -> Vec<SceneOp> {
    let mut ops = vec![
        // `_menu`: it casts its surface's shadows (`.menu-surface`, see
        // `Scene::cast_shadow`); apps can't set `_` props.
        create(
            root,
            NodeKind::Group,
            json!({"x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h, "_menu": true}),
        ),
        create(
            root + 1,
            NodeKind::Rect,
            json!({"w": rect.w, "h": rect.h, "color": "$surface", "radius": theme::radius::M, "border_color": "$border", "border_width": 1,
                   "class": "menu-surface"}),
        ),
        create(
            root + 2,
            NodeKind::Rect,
            json!({"x": 4, "y": 4.0 + highlight as f32 * ROW, "w": rect.w - 8.0, "h": ROW, "color": "$selection", "radius": theme::radius::S,
                   "transition": {"y": 80}}),
        ),
        insert(root, root + 1),
        insert(root, root + 2),
        insert(ROOT, root),
    ];
    for (i, label) in labels.iter().enumerate() {
        let id = root + 10 + i as NodeId;
        let y = 4.0 + i as f32 * ROW + 5.0;
        ops.push(create(id, NodeKind::Text, json!({"x": MENU_PAD, "y": y, "w": rect.w - 2.0 * MENU_PAD, "h": 18, "text": label, "size": MENU_TEXT,
            "color": if dims.get(i).copied().unwrap_or(false) { "$muted" } else { "$text" }})));
        ops.push(insert(root, id));
        if let Some(keys) = keys.get(i).and_then(Option::as_ref) {
            // Between the labels' ids and the chevrons'.
            let id = root + 1_010 + i as NodeId;
            ops.push(create(id, NodeKind::Text, json!({"x": MENU_PAD, "y": y, "w": rect.w - 2.0 * MENU_PAD, "h": 18, "text": keys, "size": MENU_TEXT,
                "align": "right", "color": "$muted"})));
            ops.push(insert(root, id));
        }
        if chevrons.get(i).copied().unwrap_or(false) {
            // After the labels' ids (a menu has fewer than 1,000 items).
            let chevron = root + 2_010 + i as NodeId;
            ops.push(create(chevron, NodeKind::Icon, json!({"x": rect.w - MENU_PAD - 14.0, "y": y, "w": 14, "h": 18, "name": "chevron-right", "size": MENU_TEXT, "color": "$muted"})));
            ops.push(insert(root, chevron));
        }
    }
    ops
}
