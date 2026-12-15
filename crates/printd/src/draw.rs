//! Drawing a document's pages as the raster a printer takes.

use std::io::{self, Write};
use std::ops::RangeInclusive;

use pdfd::worker::{OpenFailure, Opened, Worker};
use print::plan::Plan;
use print::raster::Raster;

/// Open the document `worker` was given.
pub fn open(worker: &mut Worker) -> Result<Opened, String> {
    worker.open().map_err(|e| match e {
        OpenFailure::Locked => "the document needs a password".to_owned(),
        OpenFailure::Unreadable(why) => why,
    })
}

/// The pages to print of a document that has `count`: `asked` (from 1), or all.
pub fn pages(asked: Option<(u32, u32)>, count: u32) -> Result<RangeInclusive<u32>, String> {
    let (first, last) = asked.unwrap_or((1, count));
    if first < 1 || first > last {
        return Err(format!("{first} to {last} isn't a range of pages"));
    }
    if last > count {
        return Err(format!("it has {count} pages"));
    }
    Ok(first..=last)
}

/// Draw `pages` (from 1) onto `out`, one at a time, as `plan` says. `each` is asked
/// before every row whether to go on, and told after every page.
pub fn draw<W: Write>(
    worker: &mut Worker,
    opened: &Opened,
    plan: &Plan,
    pages: RangeInclusive<u32>,
    out: W,
    going: impl Fn() -> bool,
    mut each: impl FnMut(u32),
) -> Result<W, String> {
    let count = pages.clone().count() as u32;
    let mut raster = Raster::new(out).map_err(|e| e.to_string())?;
    for (n, page) in pages.enumerate() {
        let size = opened.page_size(page).ok_or("it has no such page")?;
        let sheet = plan.sheet(n as u32, size);
        raster.page(&plan.header(&sheet, count)).map_err(|e| e.to_string())?;
        let row = |row: &[u8]| if going() { raster.row(row) } else { Err(io::Error::other("cancelled")) };
        worker.print(page - 1, &sheet, row).map_err(|e| format!("page {page}: {e}"))?;
        each(page);
    }
    raster.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_must_be_in_the_document() {
        assert_eq!(pages(None, 3), Ok(1..=3));
        assert_eq!(pages(Some((2, 3)), 3), Ok(2..=3));
        for bad in [(0, 1), (3, 2), (2, 4)] {
            assert!(pages(Some(bad), 3).is_err(), "{bad:?}");
        }
    }
}
