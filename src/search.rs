//! Finding a piece, or something the reader wrote, by the words in it.
//!
//! The index lives in memory beside the library and is rebuilt with it
//! (ADR 0009). It holds no text: it says which paragraphs a word stands in, and
//! the ones that are shown are read again to mark it.
//!
//! The rules here are followed a second time by the reading app, over the
//! pieces a device holds, because half the looking-for happens where the stand
//! is out of reach. `tests/shared/search.json` holds the cases both are run
//! against.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use rust_stemmers::{Algorithm, Stemmer};
use serde::Serialize;

use crate::inline;
use crate::library::{Library, Piece};
use crate::marks::{Note, Quote};
use crate::topics::Plan;

/// How many of each kind an answer carries; `found` says how many there are.
const SHOWN: usize = 50;

/// How many words of a query are looked for. A paragraph pasted into the field
/// is found by its first dozen words or not at all.
const ASKED: usize = 12;

/// How much of a paragraph an excerpt shows, in characters: about two lines of
/// a phone.
const EXCERPT: usize = 160;

/// How far before the first word found an excerpt may begin, in characters.
const LEAD: usize = 60;

/// Words that say nothing about what is looked for once another word is there.
/// Short words are left out by their length (see [`terms`]); these are the
/// ones long enough to pass.
const COMMON: &[&str] = &[
    "the", "and", "for", "with", "from", "that", "this", "was", "were", "are", "что", "кто", "где", "как", "это", "или", "для", "над", "под", "при", "без",
    "про",
];

/// A stretch of text, and whether it is one of the words looked for.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct Run {
    pub text: String,
    // `skip_serializing_if` hands over a reference.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hit: bool,
}

/// The part of a piece a word stands in, in the order the screen shows them.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Title,
    Text,
    OneLiner,
    Song,
    Reference,
}

/// A piece the words were found in.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FoundPiece {
    pub id: String,
    pub title: Vec<Run>,
    /// How many paragraphs the words stand in. Zero when only the title has
    /// them.
    pub places: usize,
    /// Where the excerpt is from.
    pub part: Part,
    /// The paragraph it is from, as reading positions count them; absent when
    /// the words are not in the prose.
    pub paragraph: Option<usize>,
    /// What stands there, cut to size. The line to remember when the title
    /// alone was found.
    pub excerpt: Vec<Run>,
}

/// What of the reader's own was found.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Note,
    Quote,
}

/// A note, or a kept line with what was said about it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FoundWords {
    pub kind: Kind,
    /// The kept line's id; a note has none, there is one for a piece.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The piece it belongs to, which the library may no longer hold.
    pub piece: String,
    /// The paragraph a kept line is from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paragraph: Option<i64>,
    pub excerpt: Vec<Run>,
    /// What the reader said about a kept line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<Vec<Run>>,
    /// When a note was last written, or a line kept.
    pub at: String,
}

/// A topic of the plan that nobody has written yet.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FoundTopic {
    pub id: String,
    pub title: Vec<Run>,
    pub section: String,
}

/// How many there are of each kind, shown or not.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct Totals {
    pub pieces: usize,
    pub yours: usize,
    pub topics: usize,
}

/// What was looked through: what an empty answer is worth.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct Searched {
    pub pieces: usize,
    pub notes: usize,
    pub quotes: usize,
}

/// What a search answers.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Answer {
    /// The words that were looked for, once those that say nothing are out.
    pub words: Vec<String>,
    pub pieces: Vec<FoundPiece>,
    pub yours: Vec<FoundWords>,
    pub topics: Vec<FoundTopic>,
    pub found: Totals,
    pub searched: Searched,
}

/// One word looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    /// The word as it is compared: see [`normal`].
    word: String,
    /// What its forms have in common.
    stem: String,
    /// Whether it may be the beginning of a longer word, still being typed.
    open: bool,
}

impl Term {
    fn takes(&self, word: &str) -> bool {
        // No stemmer touches the first letter of a word, and working out a
        // stem is what a search spends its time on.
        (word.chars().next() == self.stem.chars().next() && stem(word) == self.stem) || (self.open && word.starts_with(&self.word))
    }
}

/// Where each word of the library stands.
#[derive(Debug, Clone, Default)]
pub struct Index {
    /// Every title, paragraph and closing block, as the piece it is in and its
    /// place there. The blocks of one piece stand together.
    blocks: Vec<Block>,
    /// Every form of a word that occurs, and its number.
    forms: BTreeMap<String, usize>,
    /// The numbers of the forms that share a stem.
    stems: HashMap<String, Vec<usize>>,
    /// The blocks each form stands in, in the order of `blocks`.
    standing: Vec<Vec<usize>>,
}

/// One block of a piece.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Block {
    /// The piece's place in reading order.
    piece: usize,
    part: Part,
    at: usize,
}

impl Index {
    /// Reads every word of the pieces, given in reading order.
    pub fn of<'a>(pieces: impl Iterator<Item = &'a Piece>) -> Self {
        let mut index = Self::default();
        for (piece, held) in pieces.enumerate() {
            for (part, at, text) in blocks(held) {
                let block = index.blocks.len();
                index.blocks.push(Block { piece, part, at });
                for (_, word) in words(&text) {
                    let form = index.number(word);
                    let standing = &mut index.standing[form];
                    if standing.last() != Some(&block) {
                        standing.push(block);
                    }
                }
            }
        }
        index
    }

    /// The number of a form. A library repeats its words, so the stem of each
    /// is worked out once.
    fn number(&mut self, word: String) -> usize {
        if let Some(&form) = self.forms.get(&word) {
            return form;
        }
        let form = self.standing.len();
        self.standing.push(Vec::new());
        self.stems.entry(stem(&word)).or_default().push(form);
        self.forms.insert(word, form);
        form
    }

    /// The forms of the library a word looked for stands for.
    fn forms(&self, term: &Term) -> impl Iterator<Item = usize> {
        let begun = self
            .forms
            .range(term.word.clone()..)
            .take_while(|(form, _)| term.open && form.starts_with(&term.word))
            .map(|(_, &form)| form);
        self.stems.get(&term.stem).into_iter().flatten().copied().chain(begun)
    }

    /// Which of the words each block holds, one bit for each.
    fn holding(&self, terms: &[Term]) -> Vec<usize> {
        let mut holding = vec![0; self.blocks.len()];
        for (bit, term) in terms.iter().enumerate() {
            for block in self.forms(term).flat_map(|form| &self.standing[form]) {
                holding[*block] |= 1 << bit;
            }
        }
        holding
    }
}

/// The blocks of a piece that are searched, as a reader sees them.
///
/// The neighbours are left out: they name other pieces, and every piece beside
/// the one looked for would be found with it.
fn blocks(piece: &Piece) -> impl Iterator<Item = (Part, usize, String)> {
    let one_liner = piece.one_liner.iter();
    std::iter::once((Part::Title, 0, inline::collapse(&piece.title)))
        .chain(seen(Part::Text, piece.paragraphs.iter()))
        .chain(seen(Part::OneLiner, one_liner))
        .chain(seen(Part::Song, piece.song.iter()))
        .chain(seen(Part::Reference, piece.reference.iter()))
}

fn seen<'a>(part: Part, blocks: impl Iterator<Item = &'a String>) -> impl Iterator<Item = (Part, usize, String)> {
    blocks.enumerate().map(move |(at, block)| (part, at, inline::collapse(&inline::visible(block))))
}

/// Looks for the words of a query in the library, in what the reader wrote and
/// in the plan of topics.
///
/// Everything found holds every word looked for, in any of its forms.
#[must_use]
pub fn search(library: &Library, plan: &Plan, notes: &[Note], quotes: &[Quote], query: &str) -> Answer {
    let searched = Searched {
        pieces: library.len(),
        notes: notes.len(),
        quotes: quotes.len(),
    };
    let mut terms = terms(query);
    if terms.is_empty() {
        return Answer { searched, ..Answer::default() };
    }

    // A word that stands somewhere as it was typed is that word. Taking it for
    // a beginning as well would find every "which" for a "whi" that is a name,
    // so only a word found nowhere is taken for the start of another.
    for term in &mut terms {
        term.open = term.open
            && !library.index().stems.contains_key(&term.stem)
            && !notes.iter().any(|note| stands_in(&note.body, term))
            && !quotes
                .iter()
                .any(|quote| stands_in(&quote.text, term) || quote.comment.as_deref().is_some_and(|comment| stands_in(comment, term)))
            && !plan.shelves.iter().flat_map(|shelf| &shelf.topics).any(|topic| stands_in(&topic.title, term));
    }

    let (pieces, in_pieces) = in_pieces(library, &terms, SHOWN);
    let mut yours = in_words(notes, quotes, &terms);
    let mut topics = in_plan(plan, &terms);
    let found = Totals {
        pieces: in_pieces,
        yours: yours.len(),
        topics: topics.len(),
    };
    yours.truncate(SHOWN);
    topics.truncate(SHOWN);
    Answer {
        words: terms.into_iter().map(|term| term.word).collect(),
        pieces,
        yours,
        topics,
        found,
        searched,
    }
}

/// The words of a query worth looking for.
///
/// A word of one or two letters is left out while there is a longer one, and
/// so is a word that stands in every other sentence: what is asked for with
/// "the road to Ur" is a road, and marking every "the" on the way there hides
/// it. A query of nothing else is taken as it is.
fn terms(query: &str) -> Vec<Term> {
    // A space after the last word says it is finished.
    let finished = query.chars().next_back().is_none_or(|last| !in_word(last));
    let all: Vec<String> = words(query).map(|(_, word)| word).collect();
    let last = all.len().checked_sub(1).filter(|_| !finished);

    let telling = |word: &str| (word.chars().count() > 2 || word.chars().any(char::is_numeric)) && !COMMON.contains(&word);
    let some_tell = all.iter().any(|word| telling(word));

    let mut terms: Vec<Term> = Vec::new();
    for (at, word) in all.into_iter().enumerate() {
        if some_tell && !telling(&word) {
            continue;
        }
        let open = Some(at) == last && word.chars().count() > 2;
        let stem = stem(&word);
        if let Some(known) = terms.iter_mut().find(|term| term.stem == stem) {
            known.open |= open;
        } else if terms.len() < ASKED {
            terms.push(Term { word, stem, open });
        }
    }
    terms
}

/// The pieces that hold every word, the best `shown` of them, and how many
/// there are.
///
/// Those that have more of the words in the title stand first, then those that
/// have them all in one paragraph, then those that have them in more places;
/// reading order decides the rest. All of it is told by the index: the text is
/// read again only for what is shown.
fn in_pieces(library: &Library, terms: &[Term], shown: usize) -> (Vec<FoundPiece>, usize) {
    let index = library.index();
    let holding = index.holding(terms);
    let every = (1 << terms.len()) - 1;

    let mut found: Vec<Standing> = Vec::new();
    let mut from = 0;
    while let Some(first) = index.blocks.get(from) {
        let to = from + index.blocks[from..].iter().take_while(|block| block.piece == first.piece).count();
        let held = holding[from..to].iter().fold(0, |all, held| all | held);
        if held == every {
            found.push(Standing::of(first.piece, from, &index.blocks[from..to], &holding[from..to], every));
        }
        from = to;
    }

    let count = found.len();
    // Stable, so pieces that are alike stay in reading order.
    found.sort_by_key(|standing| std::cmp::Reverse((standing.in_title, standing.meet, standing.places)));
    let pieces = found
        .iter()
        .take(shown)
        .filter_map(|standing| {
            let piece = library.at(standing.piece)?;
            let (part, at) = standing.best.map_or((Part::Title, 0), |best| (index.blocks[best].part, index.blocks[best].at));
            let shown = match part {
                // Nothing under the title has the words; the line to remember
                // says what the piece is.
                Part::Title => piece.one_liner.clone().unwrap_or_default(),
                _ => blocks(piece).find(|(of, nth, _)| (*of, *nth) == (part, at)).map(|(.., text)| text)?,
            };
            Some(FoundPiece {
                id: piece.id.clone(),
                title: marked(&inline::collapse(&piece.title), terms),
                places: standing.places,
                part,
                paragraph: (part == Part::Text).then_some(at),
                excerpt: excerpt(&shown, terms),
            })
        })
        .collect();
    (pieces, count)
}

/// How the words stand in one piece.
struct Standing {
    piece: usize,
    /// How many of the words the title has.
    in_title: u32,
    /// Whether they all meet in one paragraph.
    meet: bool,
    places: usize,
    /// The block to show, unless the title alone has them.
    best: Option<usize>,
}

impl Standing {
    fn of(piece: usize, from: usize, blocks: &[Block], holding: &[usize], every: usize) -> Self {
        let below = || {
            (from..)
                .zip(blocks.iter().zip(holding))
                .filter(|(_, (block, held))| block.part != Part::Title && **held != 0)
        };
        let in_title = blocks
            .iter()
            .zip(holding)
            .find(|(block, _)| block.part == Part::Title)
            .map_or(0, |(_, held)| held.count_ones());
        // A place is a paragraph where all the words meet; when they meet in
        // none, one that has any of them.
        let meet = below().any(|(_, (_, held))| *held == every);
        let places = below().filter(|(_, (_, held))| !meet || **held == every).count();
        // The first of those that hold the most.
        let most = below().map(|(_, (_, held))| held.count_ones()).max();
        let best = below().find(|(_, (_, held))| Some(held.count_ones()) == most).map(|(at, _)| at);
        Self {
            piece,
            in_title,
            meet,
            places,
            best,
        }
    }
}

/// The notes and kept lines that hold every word, the newest first.
fn in_words(notes: &[Note], quotes: &[Quote], terms: &[Term]) -> Vec<FoundWords> {
    let every = (1 << terms.len()) - 1;
    let notes = notes.iter().filter_map(|note| {
        let body = inline::collapse(&note.body);
        (held(&body, terms) == every).then(|| FoundWords {
            kind: Kind::Note,
            id: None,
            piece: note.piece_id.clone(),
            paragraph: None,
            excerpt: excerpt(&body, terms),
            comment: None,
            at: note.updated_at.clone(),
        })
    });
    let quotes = quotes.iter().filter_map(|quote| {
        let text = inline::collapse(&quote.text);
        let comment = quote.comment.as_deref().map(inline::collapse);
        let in_comment = comment.as_deref().map_or(0, |comment| held(comment, terms));
        (held(&text, terms) | in_comment == every).then(|| FoundWords {
            kind: Kind::Quote,
            id: Some(quote.id.clone()),
            piece: quote.piece_id.clone(),
            paragraph: Some(quote.paragraph),
            excerpt: excerpt(&text, terms),
            comment: comment.map(|comment| excerpt(&comment, terms)),
            at: quote.created_at.clone(),
        })
    });
    let mut found: Vec<FoundWords> = notes.chain(quotes).collect();
    found.sort_by(|a, b| b.at.cmp(&a.at));
    found
}

/// The topics of the plan whose title holds every word, as the plan has them.
fn in_plan(plan: &Plan, terms: &[Term]) -> Vec<FoundTopic> {
    let every = (1 << terms.len()) - 1;
    plan.shelves
        .iter()
        .flat_map(|shelf| &shelf.topics)
        .filter(|topic| held(&topic.title, terms) == every)
        .map(|topic| FoundTopic {
            id: topic.id.clone(),
            title: marked(&topic.title, terms),
            section: topic.section.clone(),
        })
        .collect()
}

fn stands_in(text: &str, term: &Term) -> bool {
    let whole = Term { open: false, ..term.clone() };
    words(text).any(|(_, word)| whole.takes(&word))
}

/// Which of the words a text holds, one bit for each.
fn held(text: &str, terms: &[Term]) -> usize {
    hits(text, terms).iter().fold(0, |held, (_, taken)| held | taken)
}

/// Where the words stand in a text, and which of them each place is.
fn hits(text: &str, terms: &[Term]) -> Vec<(Range<usize>, usize)> {
    words(text)
        .filter_map(|(range, word)| {
            let taken = terms
                .iter()
                .enumerate()
                .filter(|(_, term)| term.takes(&word))
                .fold(0, |taken, (bit, _)| taken | 1 << bit);
            (taken != 0).then_some((range, taken))
        })
        .collect()
}

/// A text as runs, whole.
fn marked(text: &str, terms: &[Term]) -> Vec<Run> {
    runs(text, 0..text.len(), &hits(text, terms))
}

fn runs(text: &str, shown: Range<usize>, hits: &[(Range<usize>, usize)]) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut from = shown.start;
    let mut push = |range: Range<usize>, hit: bool| {
        if !range.is_empty() {
            runs.push(Run {
                text: text[range].to_string(),
                hit,
            });
        }
    };
    for (hit, _) in hits.iter().filter(|(hit, _)| hit.start < shown.end && hit.end > shown.start) {
        // A word longer than the excerpt is cut with it.
        let hit = hit.start.max(shown.start)..hit.end.min(shown.end);
        push(from..hit.start, false);
        from = hit.end;
        push(hit, true);
    }
    push(from..shown.end, false);
    runs
}

/// The part of a text that shows the words, cut to size.
///
/// It begins with the sentence they are in when that is near, and otherwise
/// with a word a little before them; `…` stands where a sentence was cut.
fn excerpt(text: &str, terms: &[Term]) -> Vec<Run> {
    let hits = hits(text, terms);
    // Byte offsets of every character and of the end, so that lengths are
    // counted in characters and cuts are made between them.
    let at: Vec<usize> = text.char_indices().map(|(byte, _)| byte).chain([text.len()]).collect();
    let length = at.len() - 1;
    if length <= EXCERPT {
        return runs(text, 0..text.len(), &hits);
    }
    let chars: Vec<char> = text.chars().collect();
    let place = |byte: usize| at.partition_point(|&start| start < byte);

    // The stretch that shows the most of the words, the earliest of equals.
    let mut anchor = 0;
    let mut most = 0;
    for (first, (hit, _)) in hits.iter().enumerate() {
        let start = place(hit.start);
        let shown = hits[first..]
            .iter()
            .take_while(|(next, _)| place(next.end) <= start + EXCERPT - LEAD)
            .fold(0, |shown, (_, taken)| shown | taken)
            .count_ones();
        if shown > most {
            most = shown;
            anchor = start;
        }
    }

    let start = if anchor <= LEAD {
        0
    } else {
        let near = anchor - LEAD..=anchor;
        let sentence = near.clone().rev().find(|&at| begins_sentence(&chars, at));
        sentence.unwrap_or_else(|| near.clone().skip(LEAD / 3).find(|&at| begins_word(&chars, at)).unwrap_or(anchor))
    };
    let mut end = (start + EXCERPT).min(length);
    if end < length {
        // Back to the end of a word, past the mark that stood after it.
        while end > anchor && !(chars[end].is_whitespace() && in_word(chars[end - 1]) || ends_sentence(&chars, end)) {
            end -= 1;
        }
        // One word longer than the excerpt: cut where the size says.
        if end <= anchor {
            end = (start + EXCERPT).min(length);
        }
    }

    let mut shown = runs(text, at[start]..at[end], &hits);
    if start > 0 && !begins_sentence(&chars, start) {
        lead(&mut shown);
    }
    if end < length && !ends_sentence(&chars, end) {
        trail(&mut shown);
    }
    shown
}

fn lead(runs: &mut Vec<Run>) {
    match runs.first_mut() {
        Some(first) if !first.hit => first.text.insert(0, '…'),
        _ => runs.insert(
            0,
            Run {
                text: "…".to_string(),
                hit: false,
            },
        ),
    }
}

fn trail(runs: &mut Vec<Run>) {
    match runs.last_mut() {
        Some(last) if !last.hit => last.text.push('…'),
        _ => runs.push(Run {
            text: "…".to_string(),
            hit: false,
        }),
    }
}

fn begins_word(chars: &[char], at: usize) -> bool {
    at > 0 && chars[at - 1].is_whitespace() && !chars[at].is_whitespace()
}

/// Whether a sentence begins here: after a space that follows its end.
fn begins_sentence(chars: &[char], at: usize) -> bool {
    begins_word(chars, at) && ends_sentence(chars, at - 1)
}

/// Whether a sentence ends just before here, closing quotes and brackets
/// included.
fn ends_sentence(chars: &[char], at: usize) -> bool {
    chars.get(at).is_none_or(|next| next.is_whitespace())
        && chars[..at]
            .iter()
            .rev()
            .find(|ch| !matches!(ch, '»' | '"' | '”' | '’' | ')'))
            .is_some_and(|ch| matches!(ch, '.' | '!' | '?' | '…'))
}

/// The words of a text, where each stands and what it is compared as.
///
/// A hyphen and an apostrophe end a word: "Jeanne d'Arc" is found by "arc", and
/// the letter left over is too short to be looked for.
fn words(text: &str) -> impl Iterator<Item = (Range<usize>, String)> {
    let mut rest = text.char_indices().peekable();
    std::iter::from_fn(move || {
        let start = loop {
            let (at, ch) = rest.next()?;
            if in_word(ch) {
                break at;
            }
        };
        while rest.next_if(|&(_, ch)| in_word(ch)).is_some() {}
        let end = rest.peek().map_or(text.len(), |&(at, _)| at);
        Some((start..end, normal(&text[start..end])))
    })
}

/// A letter, a digit, or an accent written as a character of its own.
fn in_word(ch: char) -> bool {
    ch.is_alphanumeric() || ('\u{300}'..='\u{36f}').contains(&ch)
}

/// A word as it is compared: lower case, `ё` as `е`, and without the stress
/// marks an encyclopedia puts over a vowel - nobody types either when looking.
fn normal(word: &str) -> String {
    word.chars()
        .filter(|ch| !matches!(ch, '\u{300}' | '\u{301}'))
        .flat_map(char::to_lowercase)
        .map(|ch| if ch == 'ё' { 'е' } else { ch })
        .collect()
}

/// What the forms of a word have in common.
///
/// The language is told by the script: the format was born in Russian and is
/// read in English, and a library that holds both needs no setting for it.
fn stem(word: &str) -> String {
    let algorithm = if word.chars().any(|ch| ('\u{400}'..='\u{4ff}').contains(&ch)) {
        Algorithm::Russian
    } else if word.chars().any(|ch| ch.is_ascii_alphabetic()) {
        Algorithm::English
    } else {
        return word.to_string();
    };
    Stemmer::create(algorithm).stem(word).into_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::topics::{Shelf, Topic};

    /// The cases both sides are run against. Runs are written with the words
    /// found in square brackets, so a case reads as the screen does.
    #[derive(serde::Deserialize)]
    struct Shared {
        stems: BTreeMap<String, String>,
        library: Vec<Written>,
        notes: Vec<Note>,
        quotes: Vec<Quote>,
        plan: Vec<Planned>,
        cases: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    struct Written {
        id: String,
        title: String,
        paragraphs: Vec<String>,
        one_liner: Option<String>,
        #[serde(default)]
        song: Vec<String>,
        #[serde(default)]
        reference: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    struct Planned {
        id: String,
        title: String,
        section: String,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        query: String,
        words: Vec<String>,
        #[serde(default)]
        pieces: Vec<serde_json::Value>,
        #[serde(default)]
        yours: Vec<serde_json::Value>,
        #[serde(default)]
        topics: Vec<String>,
    }

    fn shared() -> Shared {
        serde_json::from_str(include_str!("../tests/shared/search.json")).expect("the shared cases")
    }

    fn library(written: &[Written]) -> Library {
        Library::of(
            written
                .iter()
                .map(|piece| Piece {
                    id: piece.id.clone(),
                    section: piece.id.split('/').next().unwrap_or_default().to_string(),
                    title: piece.title.clone(),
                    paragraphs: piece.paragraphs.clone(),
                    one_liner: piece.one_liner.clone(),
                    song: piece.song.clone(),
                    reference: piece.reference.clone(),
                    ..Piece::default()
                })
                .collect(),
        )
    }

    fn plan(planned: &[Planned]) -> Plan {
        Plan {
            shelves: planned
                .iter()
                .map(|topic| Shelf {
                    id: topic.section.to_lowercase(),
                    title: topic.section.clone(),
                    topics: vec![Topic {
                        id: topic.id.clone(),
                        title: topic.title.clone(),
                        section: topic.section.clone(),
                    }],
                })
                .collect(),
        }
    }

    fn bracketed(runs: &[Run]) -> String {
        runs.iter()
            .map(|run| if run.hit { format!("[{}]", run.text) } else { run.text.clone() })
            .collect()
    }

    #[test]
    fn the_shared_cases_hold_here() {
        let shared = shared();
        for (word, expected) in &shared.stems {
            assert_eq!(&stem(word), expected, "the stem of {word}");
        }
        let library = library(&shared.library);
        let plan = plan(&shared.plan);
        assert!(shared.cases.len() >= 20, "the shared cases were not read");
        for case in &shared.cases {
            let answer = search(&library, &plan, &shared.notes, &shared.quotes, &case.query);
            let pieces: Vec<serde_json::Value> = answer
                .pieces
                .iter()
                .map(|piece| {
                    serde_json::json!({
                        "id": piece.id, "title": bracketed(&piece.title), "places": piece.places,
                        "part": piece.part, "paragraph": piece.paragraph, "excerpt": bracketed(&piece.excerpt),
                    })
                })
                .collect();
            let yours: Vec<serde_json::Value> = answer
                .yours
                .iter()
                .map(|words| {
                    serde_json::json!({
                        "kind": words.kind, "id": words.id, "piece": words.piece,
                        "excerpt": bracketed(&words.excerpt), "comment": words.comment.as_deref().map(bracketed),
                    })
                })
                .collect();
            let topics: Vec<String> = answer.topics.iter().map(|topic| bracketed(&topic.title)).collect();
            assert_eq!(answer.words, case.words, "{}: words", case.name);
            assert_eq!(pieces, case.pieces, "{}: pieces", case.name);
            assert_eq!(yours, case.yours, "{}: yours", case.name);
            assert_eq!(topics, case.topics, "{}: topics", case.name);
        }
    }

    fn alone(query: &str, library: &Library) -> Answer {
        search(library, &Plan::default(), &[], &[], query)
    }

    fn piece(id: &str, paragraphs: &[&str]) -> Piece {
        Piece {
            id: id.to_string(),
            title: "Untitled".to_string(),
            paragraphs: paragraphs.iter().map(ToString::to_string).collect(),
            ..Piece::default()
        }
    }

    #[test]
    fn words_are_the_ones_on_the_screen() {
        let mut held = piece("a/1", &["The **sal**t of [[02 — History/The road|the caravan]], *plain*."]);
        held.neighbours = vec!["[[02 — History/Harbour]] — beside it.".to_string()];
        let library = Library::of(vec![held]);
        assert_eq!(bracketed(&alone("salt ", &library).pieces[0].excerpt), "The [salt] of the caravan, plain.");
        assert_eq!(alone("caravan ", &library).pieces.len(), 1);
        assert!(alone("history ", &library).pieces.is_empty(), "the path of a link is not on the screen");
        assert!(alone("harbour ", &library).pieces.is_empty(), "a neighbour is another piece's name");
    }

    #[test]
    fn every_word_of_the_library_finds_each_piece_it_stands_in() {
        // What the index says and what reading every block says are the same.
        let library = library(&shared().library);
        let mut asked = 0;
        for form in library.index().forms.keys() {
            let query = format!("{form} ");
            let terms = terms(&query);
            let expected: BTreeSet<&str> = library
                .pieces()
                .filter(|piece| blocks(piece).any(|(.., text)| held(&text, &terms) != 0))
                .map(|piece| piece.id.as_str())
                .collect();
            let answer = alone(&query, &library);
            let found: BTreeSet<&str> = answer.pieces.iter().map(|piece| piece.id.as_str()).collect();
            assert!(!expected.is_empty(), "{form} stands nowhere");
            assert_eq!(found, expected, "{form}");
            asked += 1;
        }
        assert!(asked > 100, "only {asked} words were asked for");
    }

    #[test]
    fn the_title_stands_first_then_words_that_meet_then_the_most_places() {
        let titled = Piece {
            title: "Salt".to_string(),
            ..piece("a/5-titled", &["A road."])
        };
        let library = Library::of(vec![
            piece("a/1-scattered", &["Salt.", "Road.", "Salt.", "Road."]),
            piece("a/2-meets-once", &["Salt on the road."]),
            piece("a/3-meets-twice", &["Salt, road.", "Road, salt."]),
            piece("a/4-lacks-one", &["Salt, salt and salt."]),
            titled,
        ]);
        let answer = alone("road salt ", &library);
        let order: Vec<(&str, usize)> = answer.pieces.iter().map(|piece| (piece.id.as_str(), piece.places)).collect();
        assert_eq!(order, [("a/5-titled", 1), ("a/3-meets-twice", 2), ("a/2-meets-once", 1), ("a/1-scattered", 4)]);
    }

    #[test]
    fn a_long_answer_is_cut_and_says_how_long_it_was() {
        let library = Library::of((0..SHOWN + 7).map(|at| piece(&format!("a/{at:03}"), &["Salt."])).collect());
        let answer = alone("salt", &library);
        assert_eq!(answer.pieces.len(), SHOWN);
        assert_eq!(answer.found.pieces, SHOWN + 7);
        assert_eq!(answer.searched.pieces, SHOWN + 7);
        assert_eq!(answer.pieces[0].id, "a/000", "equals stay in reading order");
    }

    #[test]
    fn an_excerpt_is_never_longer_than_it_should_be() {
        let wall = "x".repeat(400);
        let long = format!("{} salt {}", "word ".repeat(80), "word ".repeat(80));
        for text in [format!("salt{wall}"), format!("{wall} salt"), format!("salt {wall}"), long] {
            let shown = excerpt(&text, &terms("salt"));
            let length = shown.iter().map(|run| run.text.chars().count()).sum::<usize>();
            assert!(length <= EXCERPT + 2, "{length} characters of {text:.20}");
            assert!(shown.iter().any(|run| run.hit), "the word is not in the excerpt of {text:.20}");
        }
    }

    #[test]
    fn a_pasted_page_asks_for_its_first_words() {
        let page = (0..400).map(|at| format!("word{at}")).collect::<Vec<_>>().join(" ");
        assert_eq!(terms(&page).len(), ASKED);
    }
}
