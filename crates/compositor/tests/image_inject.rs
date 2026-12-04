//! The image's own session.conf never starts the compositor taking injected
//! input: `--inject` lets any tool on the bus click and type as the person, so on
//! a device only a dev `/data/session.conf` may add it.

#[test]
fn the_image_starts_the_compositor_without_inject() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../image/board/common/rootfs-overlay/etc/idealos/session.conf"
    );
    let conf = std::fs::read_to_string(path).expect("the image's session.conf");
    let lines: Vec<&str> = conf
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#') && l.split_whitespace().next() == Some("compositor"))
        .collect();
    assert_eq!(lines.len(), 1, "one compositor line: {lines:?}");
    assert!(lines[0].contains("--backend kms"), "{}", lines[0]);
    assert!(!lines[0].split_whitespace().any(|w| w == "--inject"), "{}", lines[0]);
}
