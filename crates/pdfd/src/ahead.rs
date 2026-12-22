//! Which pages to draw before they're asked for: the next ones the way the reader
//! is going, so that they're ready when they're scrolled to.

use crate::worker::Job;

/// Most pages drawn ahead.
pub const MOST: u32 = 2;

/// The pages to draw ahead, soonest needed first.
///
/// `attached` is the pages on screen, at their sizes in pixels, and `newest` the one
/// attached last: the reader is going back if that's the first of them. A page is
/// drawn ahead only if `same_size` says it's as big (in points) as the page it
/// follows, as then it will be wanted at the same size in pixels; at any other it
/// would be drawn for nothing. Together they take at most `room` bytes.
pub fn next(
    attached: &[Job],
    newest: u32,
    pages: u32,
    room: usize,
    same_size: impl Fn(u32, u32) -> bool,
) -> Vec<Job> {
    let first = attached.iter().min_by_key(|j| j.page);
    let last = attached.iter().max_by_key(|j| j.page);
    let (Some(&first), Some(&last)) = (first, last) else { return Vec::new() };
    let back = first.page != last.page && newest == first.page;
    let edge = if back { first } else { last };
    let bytes = edge.width as usize * edge.height as usize * 4;
    let count = MOST.min(u32::try_from(room / bytes.max(1)).unwrap_or(MOST));
    (1..=count)
        .map_while(|n| if back { edge.page.checked_sub(n) } else { edge.page.checked_add(n) })
        .take_while(|&page| (1..=pages).contains(&page) && same_size(edge.page, page))
        .map(|page| Job { page, ..edge })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pages: &[u32]) -> Vec<Job> {
        pages.iter().map(|&page| Job { page, width: 10, height: 10 }).collect()
    }

    fn pages(attached: &[u32], newest: u32, room: usize) -> Vec<u32> {
        // Ten pages, of which page 8 is another size.
        next(&at(attached), newest, 10, room, |a, b| (a == 8) == (b == 8)).iter().map(|j| j.page).collect()
    }

    #[test]
    fn the_pages_ahead_are_the_way_the_reader_is_going() {
        assert_eq!(pages(&[3, 4, 5], 5, 1000), [6, 7]);
        assert_eq!(pages(&[3, 4, 5], 3, 1000), [2, 1]);
        assert_eq!(pages(&[4], 4, 1000), [5, 6], "one page: on");
        assert_eq!(pages(&[], 1, 1000), [0; 0]);
    }

    #[test]
    fn they_stop_at_the_ends_another_size_or_no_room() {
        assert_eq!(pages(&[9, 10], 10, 1000), [0; 0]);
        assert_eq!(pages(&[2, 3], 2, 1000), [1]);
        assert_eq!(pages(&[5, 6], 6, 1000), [7], "8 is another size");
        assert_eq!(pages(&[3], 3, 799), [4], "each takes 400 bytes");
        assert_eq!(pages(&[3], 3, 399), [0; 0]);
    }
}
