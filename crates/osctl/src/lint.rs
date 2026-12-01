//! `osctl inspect lint`: layout mistakes found in a window's tree, as
//! `inspect_tree` gives it.
//!
//! - `fixed-height`: the window gets taller and nothing in it grows or moves
//!   (the compositor lays it out again 100 pixels taller to see).
//! - `text-cut`: a node's text needs more room than it was given.
//! - `zero-size`: a node with something to show is drawn 0 wide or 0 high.
//! - `overflow`: a node sticks out of its parent (anything but a scroll view).
//! - `cut-off`: a node is clipped, with no scroll view to scroll it into view.
//! - `truncated` (a note, not a warning): a `truncate` label's text ends in "…".
//!
//! Only the outermost node of a subtree that overflows or is cut off is
//! reported, not everything inside it.

use protocol::NodeKind;
use protocol::scene::{InspectNode, InspectRect, InspectTreeResult};
use serde::Serialize;
use serde_json::Value;

use crate::inspect::node_ref;

/// How much a size or edge may be off before it counts, for rounding.
const SLACK: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Warning,
    Note,
}

/// One problem found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub level: Level,
    pub rule: &'static str,
    /// The node's id, or none for the window as a whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<u64>,
    /// What's wrong, in a line.
    pub message: String,
}

/// Everything wrong with `tree`'s window, warnings first, then in tree order.
pub fn lint(tree: &InspectTreeResult) -> Vec<Finding> {
    let mut out = Vec::new();
    if tree.follows_height == Some(false) {
        out.push(Finding {
            level: Level::Warning,
            rule: "fixed-height",
            node: None,
            message: "the window gets taller but nothing in it grows or moves, so the extra height is left \
                      empty; give the part that should take it (a list, a scroll view) grow=1"
                .into(),
        });
    }
    visit(&tree.root, Within { parent: None, reported: false, scrolling: false }, &mut out);
    out.sort_by_key(|f| f.level == Level::Note);
    out
}

/// Where a node is.
#[derive(Clone, Copy)]
struct Within<'a> {
    parent: Option<&'a InspectNode>,
    /// An overflow or a cut was reported for something it's in.
    reported: bool,
    /// It's in something that scrolls, so being clipped is how it's meant to be.
    scrolling: bool,
}

/// Kinds that scroll what's in them (a table is a list with columns).
fn scrolls(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Scroll | NodeKind::Vlist | NodeKind::TextArea)
}

/// `n` and what's in it.
fn visit(n: &InspectNode, at: Within, out: &mut Vec<Finding>) {
    let Within { parent, reported, scrolling } = at;
    // Not drawn (hidden, or in something hidden): nothing to say about it.
    let Some(rect) = n.rect else { return };
    let warn = |rule: &'static str, message: String| Finding {
        level: Level::Warning,
        rule,
        node: Some(n.id),
        message,
    };
    let mut cut = reported;
    let flat = rect.w <= 0.0 || rect.h <= 0.0;

    // A node drawn 0 wide or high gets `zero-size` instead, which says more.
    if let Some(c) = n.content.filter(|_| !flat) {
        let truncates = n.props.get("truncate").and_then(Value::as_bool) == Some(true);
        if truncates {
            if c.w > rect.w + SLACK {
                out.push(Finding {
                    level: Level::Note,
                    rule: "truncated",
                    node: Some(n.id),
                    message: format!("{} shows {} of its {} wide text", node_ref(n), px(rect.w), px(c.w)),
                });
            }
        } else if c.w > rect.w + SLACK || c.h > rect.h + SLACK {
            out.push(Finding {
                level: Level::Warning,
                rule: "text-cut",
                node: Some(n.id),
                message: format!(
                    "{}'s text needs {}×{} but it has {}×{}",
                    node_ref(n),
                    px(c.w),
                    px(c.h),
                    px(rect.w),
                    px(rect.h)
                ),
            });
        }
    }

    if flat {
        let has_text = n.content.is_some_and(|c| c.w > 0.0 && c.h > 0.0);
        let has_children = n.children.iter().any(|c| c.rect.is_some_and(|r| r.w > 0.0 && r.h > 0.0));
        if has_text || has_children {
            let what = if has_text { "text" } else { "children" };
            out.push(warn(
                "zero-size",
                format!("{} is {}×{}, so its {what} can't be seen", node_ref(n), px(rect.w), px(rect.h)),
            ));
        }
    }

    if !cut
        && let Some(p) = parent
        && let Some(pr) = p.rect
        && !scrolls(p.kind)
        && n.kind != NodeKind::Dialog
    {
        let sides = beyond(&rect, &pr);
        if !sides.is_empty() {
            out.push(warn(
                "overflow",
                format!("{} sticks out of {} by {}", node_ref(n), node_ref(p), sides.join(", ")),
            ));
            cut = true;
        }
    }

    if !cut
        && !scrolling
        && let Some(clip) = n.clip
    {
        let sides = beyond(&rect, &clip);
        if !sides.is_empty() {
            let how = if covers_none(&rect, &clip) { "is cut off entirely" } else { "is cut off" };
            out.push(warn(
                "cut-off",
                format!(
                    "{} {how}: past the edge by {}, with nothing to scroll",
                    node_ref(n),
                    sides.join(", ")
                ),
            ));
            cut = true;
        }
    }

    let inside = Within { parent: Some(n), reported: cut, scrolling: scrolling || scrolls(n.kind) };
    for child in &n.children {
        visit(child, inside, out);
    }
}

/// How far `r` reaches past each edge of `bound`: `12 at the bottom`, ...
fn beyond(r: &InspectRect, bound: &InspectRect) -> Vec<String> {
    let mut sides = Vec::new();
    let mut side = |by: f32, name: &str| {
        if by > SLACK {
            sides.push(format!("{} at the {name}", px(by)));
        }
    };
    side(bound.x - r.x, "left");
    side(bound.y - r.y, "top");
    side((r.x + r.w) - (bound.x + bound.w), "right");
    side((r.y + r.h) - (bound.y + bound.h), "bottom");
    sides
}

/// Whether `r` and `bound` don't overlap at all.
fn covers_none(r: &InspectRect, bound: &InspectRect) -> bool {
    r.x >= bound.x + bound.w || r.y >= bound.y + bound.h || r.x + r.w <= bound.x || r.y + r.h <= bound.y
}

/// A length in whole pixels unless it isn't.
fn px(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 { format!("{}", v.round()) } else { format!("{v:.1}") }
}

/// Findings as lines: `warning  text-cut  ...`, then a count.
pub fn format(findings: &[Finding]) -> String {
    let mut s = String::new();
    for f in findings {
        let level = match f.level {
            Level::Warning => "warning",
            Level::Note => "note   ",
        };
        s.push_str(&format!("  {level}  {:<12}  {}\n", f.rule, f.message));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A drawn node: its kind, id, rect and props, then what's in it.
    fn node(kind: &str, id: u64, rect: [f32; 4], props: Value, children: Vec<Value>) -> Value {
        let [x, y, w, h] = rect;
        json!({"id": id, "type": kind, "props": props, "rect": {"x": x, "y": y, "w": w, "h": h},
               "style": {"color": "#000000ff", "font_family": ["Inter"], "font_size": 14, "font_weight": 400},
               "children": children})
    }

    fn with(mut n: Value, key: &str, v: Value) -> Value {
        n[key] = v;
        n
    }

    fn tree(root: Value, follows_height: Option<bool>) -> InspectTreeResult {
        serde_json::from_value(json!({
            "window": {"window": 1, "title": "T", "rect": {"x": 0, "y": 0, "w": 300, "h": 400},
                       "workspace": 1, "active": true},
            "root": root,
            "follows_height": follows_height,
        }))
        .unwrap()
    }

    fn rules(t: &InspectTreeResult) -> Vec<(&'static str, Option<u64>)> {
        lint(t).into_iter().map(|f| (f.rule, f.node)).collect()
    }

    #[test]
    fn a_layout_that_fits_and_follows_the_window_has_nothing_to_say() {
        let label = with(
            node("label", 3, [10.0, 10.0, 80.0, 19.0], json!({"text": "Hello"}), vec![]),
            "content",
            json!({"w": 40, "h": 19}),
        );
        let t = tree(node("group", 1, [0.0, 0.0, 300.0, 400.0], json!({}), vec![label]), Some(true));
        assert_eq!(lint(&t), vec![]);
    }

    #[test]
    fn text_that_needs_more_room_than_it_has_is_a_warning_and_truncated_text_a_note() {
        let needs = json!({"w": 120, "h": 19});
        let label = |id: u64, rect: [f32; 4], props: Value, content: Value| {
            with(node("label", id, rect, props, vec![]), "content", content)
        };
        let cut = label(3, [0.0, 0.0, 50.0, 19.0], json!({"text": "Too long"}), needs.clone());
        // Wrapped onto two lines, it needs more height than it has.
        let tall =
            label(4, [0.0, 20.0, 120.0, 19.0], json!({"text": "Two lines"}), json!({"w": 110, "h": 38}));
        let dots = label(5, [0.0, 40.0, 50.0, 19.0], json!({"text": "Long title", "truncate": true}), needs);
        // Drawn 0 wide: that's the problem to report, not its text.
        let flat = with(
            node("button", 6, [0.0, 60.0, 0.0, 32.0], json!({"label": "Go"}), vec![]),
            "content",
            json!({"w": 60, "h": 32}),
        );
        let root = node("vstack", 1, [0.0, 0.0, 300.0, 400.0], json!({}), vec![cut, tall, dots, flat]);
        let t = tree(root, Some(true));
        assert_eq!(
            rules(&t),
            [("text-cut", Some(3)), ("text-cut", Some(4)), ("zero-size", Some(6)), ("truncated", Some(5))]
        );
        let found = lint(&t);
        assert_eq!(found[0].message, "label #3 \"Too long\"'s text needs 120×19 but it has 50×19");
        assert_eq!(found[3].level, Level::Note);
        assert_eq!(found[3].message, "label #5 \"Long title\" shows 50 of its 120 wide text");
    }

    #[test]
    fn sticking_out_of_a_parent_is_reported_once_for_the_outermost_node_but_not_in_a_scroll_view() {
        let inner = node("label", 5, [290.0, 100.0, 30.0, 19.0], json!({"text": "x"}), vec![]);
        let props = json!({"label": "Smart", "debug": "toolbar"});
        let wide = node("button", 4, [250.0, 100.0, 80.0, 32.0], props, vec![inner]);
        let row = node("hstack", 3, [0.0, 100.0, 300.0, 32.0], json!({}), vec![wide]);
        let far = with(
            node("label", 7, [0.0, 900.0, 100.0, 19.0], json!({"text": "far down"}), vec![]),
            "clip",
            json!({"x": 0, "y": 140, "w": 300, "h": 60}),
        );
        let scroll = node("scroll", 6, [0.0, 140.0, 300.0, 60.0], json!({}), vec![far]);
        let t = tree(node("vstack", 1, [0.0, 0.0, 300.0, 400.0], json!({}), vec![row, scroll]), Some(true));
        let found = lint(&t);
        assert_eq!(rules(&t), [("overflow", Some(4))]);
        assert_eq!(
            found[0].message,
            "toolbar: button #4 \"Smart\" sticks out of hstack #3 by 30 at the right"
        );
    }

    #[test]
    fn clipped_with_nothing_to_scroll_is_cut_off() {
        // Inside its parent, but the window's edge clips it.
        let edge = json!({"x": 0, "y": 0, "w": 300, "h": 400});
        let clipped = with(
            node("label", 3, [0.0, 380.0, 100.0, 40.0], json!({"text": "Footer"}), vec![]),
            "clip",
            edge.clone(),
        );
        let gone =
            with(node("label", 4, [0.0, 450.0, 100.0, 19.0], json!({"text": "Gone"}), vec![]), "clip", edge);
        let t = tree(node("vstack", 1, [0.0, 0.0, 300.0, 600.0], json!({}), vec![clipped, gone]), Some(true));
        let found = lint(&t);
        assert_eq!(rules(&t), [("cut-off", Some(3)), ("cut-off", Some(4))]);
        assert_eq!(
            found[0].message,
            "label #3 \"Footer\" is cut off: past the edge by 20 at the bottom, with nothing to scroll"
        );
        assert!(found[1].message.contains("is cut off entirely"), "{}", found[1].message);
    }

    #[test]
    fn a_window_whose_content_stays_put_as_it_grows_taller_is_a_warning() {
        let t = tree(node("vstack", 1, [0.0, 0.0, 300.0, 400.0], json!({}), vec![]), Some(false));
        assert_eq!(rules(&t), [("fixed-height", None)]);
        // An empty window: nothing to say either way.
        let empty = tree(node("group", 1, [0.0, 0.0, 300.0, 400.0], json!({}), vec![]), None);
        assert_eq!(lint(&empty), vec![]);
    }

    #[test]
    fn hidden_nodes_and_what_is_in_them_are_left_alone() {
        let mut hidden = node("vstack", 3, [0.0, 0.0, 0.0, 0.0], json!({"hidden": true}), vec![]);
        hidden.as_object_mut().unwrap().remove("rect");
        hidden["children"] = json!([node("label", 4, [0.0, 0.0, 0.0, 0.0], json!({"text": "x"}), vec![])]);
        let t = tree(node("vstack", 1, [0.0, 0.0, 300.0, 400.0], json!({}), vec![hidden]), Some(true));
        assert_eq!(lint(&t), vec![]);
    }
}
