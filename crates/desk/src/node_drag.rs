//! Dragging an app's own nodes: a node with a `drag` prop, `{"group": "3",
//! "rank": 5}`, that hears clicks can be picked up with the pointer, and takes the
//! nodes of its group of the same rank or higher with it (a card and the cards on
//! it). The compositor moves them under the pointer itself, so a drag never waits
//! on the app. On the drop the pressed node's app hears one `drag_drop` event,
//! naming the `drop_target` under the pointer, and answers by setting the nodes'
//! new places; nodes it leaves where they were slide back there.

use protocol::NodeId;
use serde_json::Value;

/// How far the pointer moves before a press becomes a drag; less is a click.
const START: f32 = 4.0;

/// A node held for dragging, and once the pointer has moved, what's moving.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeDrag {
    /// The node pressed: it hears the drop.
    pub node: NodeId,
    /// Where the pointer went down.
    pub from: (f32, f32),
    /// The nodes moving, bottom to top, once the drag has started.
    pub moving: Vec<Moving>,
}

/// A node being dragged: where its app placed it, and where it was among its
/// parent's children before it was raised above the rest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moving {
    pub node: NodeId,
    pub x: f32,
    pub y: f32,
    pub parent: NodeId,
    pub index: usize,
}

impl NodeDrag {
    pub fn new(node: NodeId, from: (f32, f32)) -> Self {
        NodeDrag { node, from, moving: Vec::new() }
    }

    /// Whether the drag has started (the pointer moved far enough).
    pub fn active(&self) -> bool {
        !self.moving.is_empty()
    }

    /// Whether the pointer at (`x`, `y`) is far enough from the press to drag.
    pub fn starts_at(&self, x: f32, y: f32) -> bool {
        (x - self.from.0).abs().max((y - self.from.1).abs()) > START
    }

    /// Where the pointer at (`x`, `y`) puts a moving node.
    pub fn place(&self, m: &Moving, x: f32, y: f32) -> (f32, f32) {
        (m.x + x - self.from.0, m.y + y - self.from.1)
    }
}

/// A `drag` prop's group and rank, if it's a good one.
pub fn key(v: Option<&Value>) -> Option<(&str, f64)> {
    let v = v?;
    Some((v.get("group")?.as_str()?, v.get("rank")?.as_f64()?))
}

/// Of `nodes` (in drawing order, each with its `drag` prop), those that go with a
/// press on one of group `group` and rank `rank`: its group's, of that rank or
/// higher, in drawing order.
pub fn group_of<'a>(
    nodes: impl IntoIterator<Item = (NodeId, Option<&'a Value>)>,
    group: &str,
    rank: f64,
) -> Vec<NodeId> {
    nodes
        .into_iter()
        .filter(|(_, v)| key(*v).is_some_and(|(g, r)| g == group && r >= rank))
        .map(|(id, _)| id)
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_press_becomes_a_drag_once_the_pointer_moves_past_four_pixels() {
        let d = NodeDrag::new(7, (100.0, 100.0));
        assert!(!d.active());
        assert!(!d.starts_at(103.0, 96.0));
        assert!(d.starts_at(105.0, 100.0));
        assert!(d.starts_at(100.0, 95.0));
    }

    #[test]
    fn moving_nodes_keep_their_offset_from_the_pointer() {
        let d = NodeDrag::new(7, (100.0, 100.0));
        let m = Moving { node: 7, x: 40.0, y: 60.0, parent: 2, index: 3 };
        assert_eq!(d.place(&m, 130.0, 90.0), (70.0, 50.0));
    }

    #[test]
    fn a_press_takes_its_groups_nodes_of_its_rank_and_higher_in_drawing_order() {
        let drag = |g: &str, r: f64| json!({"group": g, "rank": r});
        let props = [
            (1, Some(drag("a", 0.0))),
            (2, Some(drag("a", 1.0))),
            (3, Some(drag("b", 2.0))),
            (4, None),
            (5, Some(drag("a", 3.0))),
            (6, Some(json!({"group": "a"}))),
            (7, Some(drag("a", 2.0))),
        ];
        let nodes = props.iter().map(|(id, v)| (*id, v.as_ref()));
        assert_eq!(group_of(nodes, "a", 1.0), [2, 5, 7]);
        assert_eq!(key(Some(&drag("x", 4.0))), Some(("x", 4.0)));
        assert_eq!(key(Some(&json!(true))), None);
        assert_eq!(key(None), None);
    }
}
