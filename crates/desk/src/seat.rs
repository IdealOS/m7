//! One pointer and keyboard on the desktop: where the cursor is, and what an
//! input does to the windows. Apart from [`crate::input`], whose keys and
//! pointer events it takes, because it works the window manager.

use protocol::NodeId;

use crate::input::{Input, Mods, clamp, moved};
use crate::scene::Scene;
use crate::wm::WindowManager;

/// What one input changed, for the backend to act on.
#[derive(Debug, Default, PartialEq)]
pub struct Effect {
    /// The cursor moved, so a hardware cursor must follow it.
    pub cursor_moved: bool,
    /// A title-bar drag of this window ended.
    pub dropped: Option<NodeId>,
    /// An action raised this window.
    pub raised: Option<NodeId>,
}

/// One pointer and keyboard. The cursor stays inside the screen.
#[derive(Debug)]
pub struct Seat {
    cursor: (f32, f32),
    bounds: (f32, f32),
    mods: Mods,
}

impl Seat {
    /// A seat for a `w` by `h` screen, with the cursor in the middle.
    pub fn new(w: f32, h: f32) -> Seat {
        Seat { cursor: (w / 2.0, h / 2.0), bounds: (w, h), mods: Mods::default() }
    }

    pub fn cursor(&self) -> (f32, f32) {
        self.cursor
    }

    /// The modifier keys held now.
    pub fn mods(&self) -> Mods {
        self.mods
    }

    /// The screen size the cursor is kept inside.
    pub fn bounds(&self) -> (f32, f32) {
        self.bounds
    }

    /// The screen changed size; pull the cursor back inside it.
    pub fn set_bounds(&mut self, w: f32, h: f32) {
        self.bounds = (w, h);
        self.cursor = self.clamp(self.cursor.0, self.cursor.1);
    }

    /// Make each run of pointer moves in `inputs` one move to where the run ends
    /// (kept on screen at every step, as handling them one by one would), so a
    /// batch costs one hover, not one per move. A mouse reports about 125 moves a
    /// second; over a window of thousands of nodes, handling each one fell behind
    /// every frame drawn, and the cursor trailed the mouse by half a second.
    /// Everything else keeps its place and order: a click still lands where the
    /// moves before it took the pointer.
    pub fn coalesce(&self, inputs: &mut Vec<Input>) {
        let mut at = self.cursor;
        let mut out: Vec<Input> = Vec::with_capacity(inputs.len());
        for input in inputs.drain(..) {
            let Some(to) = moved(at, &input, self.bounds) else {
                out.push(input);
                continue;
            };
            at = to;
            match out.last_mut() {
                Some(last @ (Input::Motion { .. } | Input::MotionTo { .. })) => {
                    *last = Input::MotionTo { x: to.0, y: to.1 }
                }
                _ => out.push(input),
            }
        }
        *inputs = out;
    }

    pub fn handle(&mut self, input: Input, scene: &mut Scene, wm: &mut WindowManager) -> Effect {
        match input {
            Input::Motion { dx, dy } => self.move_to(self.cursor.0 + dx, self.cursor.1 + dy, scene, wm),
            Input::MotionTo { x, y } => self.move_to(x, y, scene, wm),
            Input::Button { pressed: true } => {
                wm.pointer_down(scene, self.cursor.0, self.cursor.1);
                Effect::default()
            }
            Input::Button { pressed: false } => Effect { dropped: wm.pointer_up(), ..Effect::default() },
            // The desktop handles keys, scrolling and context menus before the seat sees input.
            Input::Key { .. }
            | Input::KeyUp { .. }
            | Input::KeysUp
            | Input::Scroll { .. }
            | Input::Pinch { .. }
            | Input::Keyboard { .. }
            | Input::PadButton { .. }
            | Input::Media(_)
            | Input::Secondary { .. } => Effect::default(),
            Input::Modifiers(mods) => {
                self.mods = mods;
                Effect::default()
            }
        }
    }

    fn clamp(&self, x: f32, y: f32) -> (f32, f32) {
        clamp(self.bounds, x, y)
    }

    fn move_to(&mut self, x: f32, y: f32, scene: &mut Scene, wm: &mut WindowManager) -> Effect {
        let to = self.clamp(x, y);
        if to == self.cursor {
            return Effect::default();
        }
        self.cursor = to;
        if wm.is_dragging() {
            wm.pointer_move(scene, to.0, to.1);
        }
        Effect { cursor_moved: true, ..Effect::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use crate::input::*;

    fn desktop() -> (Scene, WindowManager, Seat) {
        let mut scene = Scene::new();
        scene.apply_all(demo::build(1280.0, 800.0, 3));
        scene.clear_dirty();
        (scene, WindowManager::default(), Seat::new(1280.0, 800.0))
    }

    fn windows(scene: &Scene) -> Vec<NodeId> {
        scene.top_level().iter().copied().filter(|&id| id >= 1000).collect()
    }

    #[test]
    fn a_run_of_moves_becomes_one_to_where_it_ends_and_nothing_else_moves() {
        let (_, _, seat) = desktop();
        let start = seat.cursor();
        let down = Input::Button { pressed: true };
        let key = Input::Key { key: Key::Char('a'), mods: Mods::default() };
        let mut inputs: Vec<Input> = (0..500).map(|_| Input::Motion { dx: 1.0, dy: 0.5 }).collect();
        inputs.push(down);
        inputs.push(Input::Motion { dx: -3.0, dy: 0.0 });
        inputs.push(key);
        seat.coalesce(&mut inputs);
        let end = (start.0 + 500.0, start.1 + 250.0);
        assert_eq!(
            inputs,
            vec![Input::MotionTo { x: end.0, y: end.1 }, down, Input::Motion { dx: -3.0, dy: 0.0 }, key,],
            "a lone move is left as it is"
        );
    }

    #[test]
    fn coalesced_moves_stop_at_the_screens_edge_at_every_step() {
        let (_, _, seat) = desktop();
        let (x, y) = seat.cursor();
        // Into the left edge, then back 5: one by one that ends 5 from the edge.
        let mut inputs = vec![
            Input::Motion { dx: -5000.0, dy: 0.0 },
            Input::Motion { dx: 5.0, dy: 0.0 },
            Input::MotionTo { x: 2000.0, y: y + 1.0 },
            Input::Motion { dx: -10.0, dy: 0.0 },
        ];
        let mut one_by_one = Seat::new(1280.0, 800.0);
        one_by_one.cursor = (x, y);
        let (mut scene, mut wm, _) = desktop();
        for i in &inputs {
            one_by_one.handle(*i, &mut scene, &mut wm);
        }
        seat.coalesce(&mut inputs);
        let (ex, ey) = one_by_one.cursor();
        assert_eq!(inputs, vec![Input::MotionTo { x: ex, y: ey }]);
        assert_eq!((ex, ey), (1279.0 - 10.0, y + 1.0));
    }

    #[test]
    fn relative_motion_stays_on_screen() {
        let (mut scene, mut wm, mut seat) = desktop();
        seat.handle(Input::Motion { dx: -5000.0, dy: 5000.0 }, &mut scene, &mut wm);
        assert_eq!(seat.cursor(), (0.0, 799.0));
        // Pushing further against the edge moves nothing.
        let effect = seat.handle(Input::Motion { dx: -1.0, dy: 1.0 }, &mut scene, &mut wm);
        assert_eq!(effect, Effect::default());
        seat.set_bounds(640.0, 480.0);
        assert_eq!(seat.cursor(), (0.0, 479.0));
    }

    #[test]
    fn dragging_a_title_bar_moves_the_window_and_reports_the_drop() {
        let (mut scene, mut wm, mut seat) = desktop();
        let top = *windows(&scene).last().unwrap();
        let r = scene.local_rect(top).unwrap();
        let grab = (r.x + 150.0, r.y + 10.0);

        seat.handle(Input::MotionTo { x: grab.0, y: grab.1 }, &mut scene, &mut wm);
        seat.handle(Input::Button { pressed: true }, &mut scene, &mut wm);
        // A mouse and a tablet drive the same drag.
        seat.handle(Input::Motion { dx: 40.0, dy: 20.0 }, &mut scene, &mut wm);
        let moved = seat.handle(Input::MotionTo { x: grab.0 + 100.0, y: grab.1 + 60.0 }, &mut scene, &mut wm);
        assert!(moved.cursor_moved);
        assert!(scene.is_dirty());
        let up = seat.handle(Input::Button { pressed: false }, &mut scene, &mut wm);
        assert_eq!(up.dropped, Some(top));

        let after = scene.local_rect(top).unwrap();
        assert_eq!((after.x, after.y), (r.x + 100.0, r.y + 60.0));
    }

    #[test]
    fn clicking_without_a_drag_drops_nothing() {
        let (mut scene, mut wm, mut seat) = desktop();
        seat.handle(Input::MotionTo { x: 5.0, y: 700.0 }, &mut scene, &mut wm); // empty desktop
        seat.handle(Input::Button { pressed: true }, &mut scene, &mut wm);
        let up = seat.handle(Input::Button { pressed: false }, &mut scene, &mut wm);
        assert_eq!(up.dropped, None);
        assert!(!scene.is_dirty());
    }

    #[test]
    fn next_window_visits_every_window_in_turn() {
        let (mut scene, mut wm, _) = desktop();
        let start = windows(&scene);
        let mut raised = Vec::new();
        for _ in 0..start.len() {
            raised.push(wm.raise_next(&mut scene).unwrap());
        }
        assert_eq!(raised, start, "each press raises the bottom-most window");
        assert_eq!(windows(&scene), start, "a full cycle restores the stacking order");
        // Previous undoes next, wherever it is in the cycle.
        wm.raise_next(&mut scene);
        wm.raise_next(&mut scene);
        wm.raise_previous(&mut scene);
        wm.raise_previous(&mut scene);
        assert_eq!(windows(&scene), start);
        let back: Vec<NodeId> = start.iter().map(|_| wm.raise_previous(&mut scene).unwrap()).collect();
        assert_eq!(back, [start[1], start[0], start[2]], "each press goes one window back");
        assert_eq!(windows(&scene), start);
    }
}
