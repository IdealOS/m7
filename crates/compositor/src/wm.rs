//! Window manager v0: click to raise, drag by the title bar, minimize.
//!
//! A minimized window stays in the scene, alive, but hidden: off the screen, out
//! of hit testing and of the focus order (both go by [`is_window`]). The window
//! switcher still visits it ([`WindowManager::raise_next`]), and the desktop shows
//! an entry for it in the top bar to restore it from.
//!
//! A desktop widget (`"desktop_widget": true`) is a window too, but one that
//! lives on the desktop: it stays under the other windows (the desktop puts it
//! back there, see [`is_desktop_widget`]), the switcher never visits it, and it's
//! dragged by any part of it, as it has no title bar.
//!
//! A window is any root child with `"window": true`. Input is handled entirely
//! inside the compositor, with no round trip to the app that owns the window;
//! that is the "thick compositor" rule from the feature list.

use protocol::{NodeId, SceneOp};
use serde_json::{Value, json};

use crate::scene::{Scene, num};

/// A title bar's height until the style sheet says otherwise (see
/// [`crate::apps::title_bar_height`]). Each window's frame has its own in its
/// `title_height` prop: see [`title_height`].
pub const TITLE_BAR_HEIGHT: f32 = 36.0;

#[derive(Debug, Default)]
pub struct WindowManager {
    drag: Option<Drag>,
    /// Minimized windows, in the order they were minimized.
    minimized: Vec<NodeId>,
    /// The workspace shown (0 before the desktop says, which counts as 1): the
    /// switcher visits only its minimized windows.
    pub workspace: u32,
    /// How far up a window can be dragged: the top menu's bottom edge.
    top: f32,
}

#[derive(Debug)]
struct Drag {
    window: NodeId,
    grab_dx: f32,
    grab_dy: f32,
}

impl WindowManager {
    /// One whose windows stay under a top menu that ends at `top`.
    pub fn under(top: f32) -> WindowManager {
        WindowManager { top, ..WindowManager::default() }
    }

    /// Topmost window under the point, if any.
    pub fn window_at(&self, scene: &Scene, x: f32, y: f32) -> Option<NodeId> {
        scene
            .top_level()
            .iter()
            .rev()
            .copied()
            .find(|&id| is_window(scene, id) && scene.local_rect(id).is_some_and(|r| r.contains(x, y)))
    }

    pub fn pointer_down(&mut self, scene: &mut Scene, x: f32, y: f32) {
        let Some(id) = self.window_at(scene, x, y) else { return };
        // A desktop widget stays under the windows.
        if !is_desktop_widget(scene, id) {
            scene.raise(id);
        }
        let r = scene.local_rect(id).expect("window exists");
        if y - r.y < title_height(scene, id) || is_desktop_widget(scene, id) {
            self.drag = Some(Drag { window: id, grab_dx: x - r.x, grab_dy: y - r.y });
        }
    }

    pub fn pointer_move(&mut self, scene: &mut Scene, x: f32, y: f32) {
        if let Some(d) = &self.drag {
            let props = json!({"x": (x - d.grab_dx).round(), "y": (y - d.grab_dy).round().max(self.top)});
            scene.apply(SceneOp::Set {
                id: d.window,
                props: props.as_object().expect("object literal").clone(),
            });
        }
    }

    /// End any drag. Returns the window that was being dragged.
    pub fn pointer_up(&mut self) -> Option<NodeId> {
        self.drag.take().map(|d| d.window)
    }

    /// Raise the bottom-most window, so repeating this visits every window,
    /// minimized ones on this workspace too (the caller restores one it raises:
    /// see [`WindowManager::is_minimized`]). Does nothing during a drag. Returns the
    /// window it raised.
    pub fn raise_next(&mut self, scene: &mut Scene) -> Option<NodeId> {
        if self.drag.is_some() {
            return None;
        }
        let bottom = scene
            .top_level()
            .iter()
            .copied()
            .find(|&id| (is_window(scene, id) || self.restorable(scene, id)) && takes_turns(scene, id))?;
        scene.raise(bottom);
        Some(bottom)
    }

    /// Undo [`WindowManager::raise_next`]: the top window goes under all the
    /// others, and the one that was below it is on top. A minimized window above
    /// them all comes back first. Returns the window now on top.
    pub fn raise_previous(&mut self, scene: &mut Scene) -> Option<NodeId> {
        if self.drag.is_some() {
            return None;
        }
        let order: Vec<NodeId> = scene
            .top_level()
            .iter()
            .copied()
            .filter(|&id| (is_window(scene, id) || self.restorable(scene, id)) && takes_turns(scene, id))
            .collect();
        let (&bottom, &top) = (order.first()?, order.last()?);
        if order.len() == 1 || self.is_minimized(top) {
            return Some(top);
        }
        scene.lower(top, bottom);
        Some(order[order.len() - 2])
    }

    /// Whether `id` is a window minimized on the workspace shown. A floating
    /// window put away isn't: it comes back only when it's asked for.
    pub fn restorable(&self, scene: &Scene, id: NodeId) -> bool {
        self.minimized.contains(&id)
            && scene.node(id).is_some_and(|n| {
                n.props.get("workspace").and_then(Value::as_u64).unwrap_or(1) as u32 == self.workspace.max(1)
                    && n.props.get("floating").and_then(Value::as_bool) != Some(true)
            })
    }

    /// Minimize window `id`: hide it, ending any drag of it. Returns whether it was
    /// a window shown.
    pub fn minimize(&mut self, scene: &mut Scene, id: NodeId) -> bool {
        if !is_window(scene, id) || self.minimized.contains(&id) || is_desktop_widget(scene, id) {
            return false;
        }
        if self.drag.as_ref().is_some_and(|d| d.window == id) {
            self.drag = None;
        }
        self.minimized.push(id);
        let props = json!({"hidden": true, "minimized": true});
        scene.apply(SceneOp::Set { id, props: props.as_object().expect("object literal").clone() });
        true
    }

    /// Restore minimized window `id`: shown again (if it's on the workspace shown)
    /// and raised. Returns whether it was minimized.
    pub fn restore(&mut self, scene: &mut Scene, id: NodeId) -> bool {
        let Some(at) = self.minimized.iter().position(|&m| m == id) else { return false };
        self.minimized.remove(at);
        let ws = scene.node(id).and_then(|n| n.props.get("workspace")).and_then(Value::as_u64).unwrap_or(1);
        let props = json!({"hidden": ws as u32 != self.workspace.max(1), "minimized": Value::Null});
        scene.apply(SceneOp::Set { id, props: props.as_object().expect("object literal").clone() });
        scene.raise(id);
        true
    }

    /// Whether window `id` is minimized.
    pub fn is_minimized(&self, id: NodeId) -> bool {
        self.minimized.contains(&id)
    }

    /// Minimized windows, in the order they were minimized.
    pub fn minimized(&self) -> &[NodeId] {
        &self.minimized
    }

    /// Forget minimized windows that are gone. Returns whether any were.
    pub fn forget_gone(&mut self, scene: &Scene) -> bool {
        let before = self.minimized.len();
        self.minimized.retain(|&id| scene.node(id).is_some());
        self.minimized.len() != before
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The window being moved, if one is.
    pub fn dragged(&self) -> Option<NodeId> {
        self.drag.as_ref().map(|d| d.window)
    }
}

/// How tall window `id`'s title bar is.
pub fn title_height(scene: &Scene, id: NodeId) -> f32 {
    scene.node(id).map_or(TITLE_BAR_HEIGHT, |n| num(&n.props, "title_height", TITLE_BAR_HEIGHT))
}

/// Whether root child `id` is kept above every other window
/// (`OpenWindowParams::on_top`).
pub fn is_on_top(scene: &Scene, id: NodeId) -> bool {
    scene.node(id).is_some_and(|n| n.props.get("on_top").and_then(Value::as_bool) == Some(true))
}

/// Whether window `id` can be the active one, and the switcher visits it: one that
/// is neither under all the others for good nor over them.
pub fn takes_turns(scene: &Scene, id: NodeId) -> bool {
    !is_desktop_widget(scene, id) && !is_on_top(scene, id)
}

/// Whether root child `id` is a desktop widget's frame.
pub fn is_desktop_widget(scene: &Scene, id: NodeId) -> bool {
    scene.node(id).is_some_and(|n| n.props.get("desktop_widget").and_then(Value::as_bool) == Some(true))
}

/// Whether root child `id` is a window on the current workspace (others are hidden).
pub fn is_window(scene: &Scene, id: NodeId) -> bool {
    scene.node(id).is_some_and(|n| {
        n.props.get("window").and_then(Value::as_bool) == Some(true)
            && n.props.get("hidden").and_then(Value::as_bool) != Some(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::ROOT;
    use protocol::NodeKind;

    fn window(id: NodeId, x: f32, y: f32) -> [SceneOp; 2] {
        let props = json!({"window": true, "x": x, "y": y, "w": 100, "h": 100});
        [
            SceneOp::Create { id, kind: NodeKind::Group, props: props.as_object().unwrap().clone() },
            SceneOp::Insert { parent: ROOT, child: id, index: usize::MAX },
        ]
    }

    #[test]
    fn click_raises_and_title_drag_moves() {
        let mut scene = Scene::new();
        scene.apply_all(window(1, 0.0, 0.0));
        scene.apply_all(window(2, 50.0, 50.0));
        let mut wm = WindowManager::default();

        // Overlap region belongs to the top window (2); clicking window 1 raises it.
        assert_eq!(wm.window_at(&scene, 60.0, 60.0), Some(2));
        wm.pointer_down(&mut scene, 10.0, 10.0);
        assert_eq!(scene.top_level(), &[2, 1]);
        assert!(wm.is_dragging());

        wm.pointer_move(&mut scene, 30.0, 25.0);
        wm.pointer_up();
        let r = scene.local_rect(1).unwrap();
        assert_eq!((r.x, r.y), (20.0, 15.0));
    }

    #[test]
    fn a_minimized_window_leaves_hit_testing_and_comes_back_raised() {
        let mut scene = Scene::new();
        scene.apply_all(window(1, 0.0, 0.0));
        scene.apply_all(window(2, 300.0, 0.0));
        let mut wm = WindowManager::default();
        assert!(wm.minimize(&mut scene, 2));
        assert!(!wm.minimize(&mut scene, 2), "once");
        assert!(wm.is_minimized(2) && !is_window(&scene, 2));
        assert_eq!(wm.window_at(&scene, 310.0, 10.0), None, "nothing to hit where it was");
        // The switcher visits it, from the bottom of the stack up.
        scene.raise(1);
        assert_eq!(wm.raise_next(&mut scene), Some(2));
        assert!(wm.restore(&mut scene, 2));
        assert!(!wm.is_minimized(2) && is_window(&scene, 2));
        assert_eq!(scene.top_level().last(), Some(&2), "raised");
        assert_eq!(wm.window_at(&scene, 310.0, 10.0), Some(2));
        // Minimized on another workspace, it's restored there, still hidden.
        wm.minimize(&mut scene, 2);
        wm.workspace = 2;
        assert!(!wm.restorable(&scene, 2), "on workspace 1");
        wm.restore(&mut scene, 2);
        assert!(!is_window(&scene, 2));
    }

    #[test]
    fn a_desktop_widget_drags_by_its_body_and_the_switcher_passes_it_by() {
        let mut scene = Scene::new();
        scene.apply_all(window(1, 0.0, 0.0));
        scene.apply_all(window(2, 300.0, 0.0));
        let props = json!({"desktop_widget": true});
        scene.apply(SceneOp::Set { id: 1, props: props.as_object().unwrap().clone() });
        let mut wm = WindowManager::default();
        wm.pointer_down(&mut scene, 10.0, 80.0);
        assert!(wm.is_dragging(), "no title bar: anywhere on it");
        assert_eq!(scene.top_level(), &[1, 2], "and not raised over window 2");
        wm.pointer_move(&mut scene, 30.0, 100.0);
        assert_eq!(wm.pointer_up(), Some(1));
        let r = scene.local_rect(1).unwrap();
        assert_eq!((r.x, r.y), (20.0, 20.0));
        // The switcher has only window 2 to visit, and minimizing leaves it be.
        assert_eq!(wm.raise_next(&mut scene), Some(2));
        assert_eq!(wm.raise_next(&mut scene), Some(2));
        assert!(!wm.minimize(&mut scene, 1));
    }

    #[test]
    fn clicking_the_body_raises_without_dragging() {
        let mut scene = Scene::new();
        scene.apply_all(window(1, 0.0, 0.0));
        let mut wm = WindowManager::default();
        wm.pointer_down(&mut scene, 10.0, 80.0);
        assert!(!wm.is_dragging());
    }
}
