//! What to read next, as one rule.
//!
//! The rule stands twice, here and in `web/src/next.ts`: the stand answers
//! `GET /api/next` with it, and the app applies it to the index and the
//! reading state it holds, because the question is asked most often on a
//! train. `tests/shared/next.json` holds the cases both are run against, so
//! the two cannot come to disagree quietly.

use std::collections::HashSet;

use serde::Serialize;

use crate::library::PieceSummary;

/// What a reader is offered at the end of a piece.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Next {
    /// An unread piece from the next shelf that has one, or from the shelf
    /// just read when no other has.
    pub next: Option<PieceSummary>,
    /// The next unread piece on the shelf just read, for a reader who wants
    /// to stay. Absent when the shelf has none, or when no piece was named.
    pub on_shelf: Option<PieceSummary>,
}

/// Picks from the pieces in reading order.
///
/// Another shelf first: reading straight down one shelf turns thirty pieces
/// about paradoxes into a textbook, and the format is built for the opposite.
/// The shelves are walked on from the one just read and round again, so a
/// reader who follows the offer passes through all of them. Taking the first
/// unread piece of the library instead went back and forth between the first
/// two shelves until both ran out.
///
/// The piece just read is never the answer, read or not: it is the one on the
/// screen.
#[must_use]
pub fn pick<S: std::hash::BuildHasher>(order: &[PieceSummary], read: &HashSet<String, S>, after: Option<&str>) -> Next {
    let here = after.and_then(|id| order.iter().position(|piece| piece.id == id));
    let Some(here) = here else {
        return Next {
            next: order.iter().find(|piece| !read.contains(&piece.id)).cloned(),
            on_shelf: None,
        };
    };

    let shelf = order[here].section.as_str();
    // From the piece just read onwards, then from the top: reading order as
    // seen from here. The pieces of one shelf stand together in it.
    let ahead = || order[here + 1..].iter().chain(&order[..here]).filter(|piece| !read.contains(&piece.id));
    let on_shelf = ahead().find(|piece| piece.section == shelf).cloned();
    Next {
        next: ahead().find(|piece| piece.section != shelf).cloned().or_else(|| on_shelf.clone()),
        on_shelf,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        pieces: Vec<String>,
        read: HashSet<String>,
        after: Option<String>,
        next: Option<String>,
        on_shelf: Option<String>,
    }

    #[test]
    fn the_shared_cases_hold_here() {
        let cases: Vec<Case> = serde_json::from_str(include_str!("../tests/shared/next.json")).expect("the shared cases");
        assert!(cases.len() >= 8, "the shared cases were not read");
        for case in cases {
            let order: Vec<PieceSummary> = case
                .pieces
                .iter()
                .map(|id| PieceSummary {
                    id: id.clone(),
                    section: id.split('/').next().unwrap_or_default().to_string(),
                    title: id.clone(),
                    ..PieceSummary::default()
                })
                .collect();
            let picked = pick(&order, &case.read, case.after.as_deref());
            assert_eq!(picked.next.map(|piece| piece.id), case.next, "{}: next", case.name);
            assert_eq!(picked.on_shelf.map(|piece| piece.id), case.on_shelf, "{}: on the shelf", case.name);
        }
    }
}
