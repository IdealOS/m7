//! A corpus page laid out through a window's resize: a run of widths from
//! the input, with its pictures' sizes from the input too. Every cache layout
//! keeps from one width to the next must give what a fresh layout gives (the
//! cache oracle, in [`simplehtml::layout::check_widths`]), on real pages whose
//! shapes a generated tree rarely has.
#![no_main]

use libfuzzer_sys::arbitrary::Unstructured;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut u = Unstructured::new(data);
    let pages = simplehtml_fuzz::pages();
    let Ok((name, doc)) = u.choose(pages) else { return };
    let widths = simplehtml_fuzz::resize_widths(&mut u);
    let sizes = simplehtml_fuzz::page_image_sizes(&mut u, doc);
    simplehtml_fuzz::save_tree(doc, &widths, &sizes);
    simplehtml_fuzz::show(|| format!("{name} at widths {widths:?}, pictures {sizes:?}"));
    let image_size = |id: simplehtml::NodeId| sizes.get(id as usize).copied().flatten();
    simplehtml_fuzz::check(doc, &widths, &image_size);
});
