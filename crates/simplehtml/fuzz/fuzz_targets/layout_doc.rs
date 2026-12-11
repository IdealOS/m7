//! Trees made directly from the input, as a misbehaving normalizer worker
//! could send: whatever [`Doc::validate`] accepts must lay out within the
//! checks. A tree it rejects is skipped, as the compositor drops it.
#![no_main]

use libfuzzer_sys::arbitrary::Unstructured;
use libfuzzer_sys::fuzz_target;
use simplehtml::Limits;

fuzz_target!(|data: &[u8]| {
    let mut u = Unstructured::new(data);
    let Ok(doc) = simplehtml_fuzz::doc(&mut u) else { return };
    if doc.validate(&Limits::default()).is_err() {
        return;
    }
    let widths = simplehtml_fuzz::widths(&mut u);
    if std::env::var_os("FUZZ_SHOW").is_some() {
        eprintln!("widths {widths:?}\n{}", doc.dump(0));
    }
    let sizes = simplehtml_fuzz::image_sizes(&mut u);
    let image_size = |id: simplehtml::NodeId| sizes.get(id as usize).copied().flatten();
    simplehtml_fuzz::check(&doc, &widths, &image_size);
});
