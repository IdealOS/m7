use compositor::layout::Layout;
use compositor::scene::{ROOT, Scene};
use protocol::{NodeKind, SceneOp};
use serde_json::json;
fn main() {
    let out = std::env::args().nth(1).unwrap();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../simplehtml/tests/corpus");
    let fixed = "<body style='margin:8px;font:14px Arial;background:#ffffff'><p>Having trouble reading this email? View it in your browser, or add us to your address book so our messages always reach your inbox.</p><table width='600' bgcolor='#eef' cellpadding='12'><tr><td width='200'><img width='180' height='120' alt='Story'></td><td><h2 style='font:bold 18px Georgia'>A story in a fixed-width table</h2><p>Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.</p></td></tr></table><p>You are receiving this because you signed up. Unsubscribe at any time from the link below.</p></body>".to_string();
    for name in ["fixed", "newsletter", "receipt", "hybrid", "thread", "reply", "rtl", "help"] {
        for w in [420.0f32, 330.0] {
            let src = if name == "fixed" {
                fixed.clone()
            } else {
                std::fs::read_to_string(format!("{dir}/{name}.html")).unwrap()
            };
            let doc = serde_json::to_value(simplehtml::normalize(&src)).unwrap();
            let mut scene = Scene::new();
            let props = |v: serde_json::Value| v.as_object().unwrap().clone();
            scene.apply_all([
                SceneOp::Create {
                    id: 1,
                    kind: NodeKind::Vstack,
                    props: props(json!({"x": 0, "y": 0, "w": w, "h": 400, "background": "#ffffff"})),
                },
                SceneOp::Insert { parent: ROOT, child: 1, index: usize::MAX },
                SceneOp::Create { id: 2, kind: NodeKind::Html, props: props(json!({"doc": doc})) },
                SceneOp::Insert { parent: 1, child: 2, index: usize::MAX },
            ]);
            let mut layout = Layout::new(compositor::fonts::ui_only());
            layout.run(&mut scene);
            let img = compositor::headless::render(&scene.draw_list(), w as u32, 400, 1.0).unwrap();
            img.save_png(std::path::Path::new(&format!("{out}/{name}-{w}.png"))).unwrap();
        }
    }
}
