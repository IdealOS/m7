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
    let widths = simplehtml_fuzz::widths(&mut u);
    let sizes = simplehtml_fuzz::image_sizes(&mut u);
    // Saved even when refused: as a regression, it must stay refused or lay out.
    simplehtml_fuzz::save_tree(&doc, &widths, &sizes);
    if doc.validate(&Limits::default()).is_err() {
        return;
    }
    simplehtml_fuzz::show(|| format!("widths {widths:?}\n{}", doc.dump(0)));
    let image_size = |id: simplehtml::NodeId| sizes.get(id as usize).copied().flatten();
    simplehtml_fuzz::check(&doc, &widths, &image_size);
});
