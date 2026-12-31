//! The library: a directory of markdown files, read into memory.
//!
//! The content is files and stays files (ADR 0002). Nothing here writes to the
//! directory; the index is rebuilt from it and held in memory, because a
//! personal library is thousands of files at most and reading them all costs
//! less than keeping a second copy of them in the database consistent.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;

use crate::inline;
use crate::revisions::digest;
use crate::search::Index;

/// Sections are directories named `NN — Title`: the number orders them, the
/// title is what a reader sees. A directory without that shape is still a
/// section, named after itself and sorted last.
const SECTION_SEPARATOR: &str = " — ";

/// The four trailing blocks a piece ends with. They are lifted out of the body
/// so the reading app can set them apart from the prose: the neighbours are
/// links, the one-liner is what a repetition card shows, the song seed is the
/// author's own workbench and not part of the read, and the reference is the
/// dry answer to "what was that, exactly" a reader wants once the story ends.
///
/// A heading that is not on this list stays in the prose, which is what makes
/// adding one to the format a change here and not a silent regression: an
/// unknown heading used to be swallowed by whichever block came before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tail {
    Neighbours,
    OneLiner,
    Song,
    Reference,
}

/// Every way a trailing block's heading is written, and the block it opens.
///
/// One table for every language a library is written in: the format was born
/// in Russian, and an English library writing `## Neighbours` kept the block
/// in its prose. The English names are the ones the reading app shows above
/// each block, so a piece reads the same in the file and on the screen.
/// Matched without regard to case, because `## In One Line` is the same
/// heading to whoever wrote it.
const TAIL_HEADINGS: &[(&str, Tail)] = &[
    ("Соседи", Tail::Neighbours),
    ("Neighbours", Tail::Neighbours),
    ("Neighbors", Tail::Neighbours),
    ("Одной строкой", Tail::OneLiner),
    ("In one line", Tail::OneLiner),
    ("Для песни", Tail::Song),
    ("Song seed", Tail::Song),
    ("Справка", Tail::Reference),
    ("Reference", Tail::Reference),
];

/// The trailing block a `## ` heading opens, if it is one of the four.
fn tail(heading: &str) -> Option<Tail> {
    let heading = heading.trim().to_lowercase();
    TAIL_HEADINGS.iter().find(|(name, _)| name.to_lowercase() == heading).map(|&(_, block)| block)
}

/// The quotation marks a one-liner may be written in, as opening and closing
/// pairs. A pair, not a set of characters to trim: an apostrophe that ends a
/// line is part of a word, and only a line that opens with a quote closes one.
const QUOTES: &[(char, char)] = &[
    ('«', '»'),
    ('"', '"'),
    ('\u{201c}', '\u{201d}'),
    ('\u{201e}', '\u{201c}'),
    ('\u{2018}', '\u{2019}'),
    ('\'', '\''),
];

/// One piece of the library, as the API returns it.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Piece {
    /// Stable identifier derived from the path: `19-lyubov-i-pary/abelyar-i-eloiza`.
    pub id: String,
    /// Section id, the part of `id` before the slash.
    pub section: String,
    /// Title, from the `topic` field or the first heading.
    pub title: String,
    /// Date from the frontmatter, if any, as written.
    pub written: Option<String>,
    /// Word count of the body as the file declares it, or as counted.
    pub words: usize,
    /// Which version this is: a digest of the piece as the API sends it. A
    /// device compares it with the copy it holds, and sends it back with
    /// "read", so the stand knows which text that was.
    pub rev: String,
    /// The prose, one block of markdown per paragraph. Reading position is an
    /// index into this, which is why it is a list and not one blob of
    /// markdown. Sent as runs of text ([`inline`]): what a reader sees is
    /// decided here, not by the app.
    #[serde(serialize_with = "inline::as_runs")]
    pub paragraphs: Vec<String>,
    /// Neighbouring pieces, as written: free text, possibly naming a piece that
    /// does not exist yet.
    #[serde(serialize_with = "inline::as_runs")]
    pub neighbours: Vec<String>,
    /// The line meant to be remembered.
    pub one_liner: Option<String>,
    /// The song seed, kept whole and shown apart from the prose.
    #[serde(serialize_with = "inline::as_runs")]
    pub song: Vec<String>,
    /// The reference block: what the piece is about, stated plainly. Shown in
    /// a frame of its own, because it deliberately breaks the voice of the
    /// story and reads as a card rather than as a last paragraph.
    #[serde(serialize_with = "inline::as_runs")]
    pub reference: Vec<String>,
    /// The file's name without its extension: what a wiki link calls the
    /// piece, which its title need not be.
    #[serde(skip)]
    pub file: String,
    /// A digest of what a reader reads: the title, the prose, the line to
    /// remember and the reference, as they look on the screen. Neighbours and
    /// the song seed are left out, because a library that grows adds to them
    /// without a word of the piece changing.
    #[serde(skip)]
    pub text_digest: String,
    /// A digest of each paragraph of the prose, in order.
    #[serde(skip)]
    pub paragraph_digests: Vec<String>,
    /// A digest of the file, which tells a piece its author changed from one
    /// this release only reads differently.
    #[serde(skip)]
    pub source: String,
    /// Where its wiki links lead: the path as written, and the id of the piece
    /// it names. A path that names nothing on the shelves is not here.
    #[serde(skip)]
    pub links: BTreeMap<String, String>,
}

/// A paragraph of a piece in which a reader's words were found.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Found {
    /// The paragraph's index, as reading positions count them: from zero.
    pub paragraph: usize,
    /// The paragraph as it is written in the published file - what the author
    /// searches for in the vault, markers and all.
    pub source: String,
}

/// A piece without its text: what a list of pieces needs and no more.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct PieceSummary {
    pub id: String,
    pub section: String,
    pub title: String,
    pub written: Option<String>,
    pub words: usize,
    pub one_liner: Option<String>,
    /// Which version of the piece the stand serves; see [`Piece::rev`].
    pub rev: String,
    /// Where the links in its text lead; see [`Piece::links`]. Here rather
    /// than with the text: a piece published later turns an old caption into
    /// a link on every device that has fetched the index since, and the index
    /// alone is enough to say what leads to a piece as well as from it.
    pub links: BTreeMap<String, String>,
}

impl Piece {
    /// Works out which version of the piece this is, once its text is in
    /// place.
    fn stamp(&mut self) -> Result<()> {
        let seen = |block: &String| inline::collapse(&inline::visible(block));
        let prose: Vec<String> = self.paragraphs.iter().map(seen).collect();
        self.paragraph_digests = prose.iter().map(|paragraph| digest(paragraph)).collect();

        // A blank line between the blocks, so that words moved from the end
        // of one to the start of the next are a change.
        let mut read = vec![self.title.clone()];
        read.extend(prose);
        read.extend(self.one_liner.clone());
        read.extend(self.reference.iter().map(seen));
        self.text_digest = digest(&read.join("\n\n"));

        // Of what is sent, not of the file: a stand that learns to read the
        // format better sends something else from the same file, and the copies
        // on the devices are out of date all the same.
        self.rev = String::new();
        self.rev = digest(&serde_json::to_string(self).context("the piece could not be written as JSON")?);
        Ok(())
    }

    fn summary(&self) -> PieceSummary {
        PieceSummary {
            id: self.id.clone(),
            section: self.section.clone(),
            title: self.title.clone(),
            written: self.written.clone(),
            words: self.words,
            one_liner: self.one_liner.clone(),
            rev: self.rev.clone(),
            links: self.links.clone(),
        }
    }
}

/// A shelf of the library.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Section {
    /// Slug of the directory name: `19-lyubov-i-pary`.
    pub id: String,
    /// Number from the directory name, used for ordering.
    pub number: Option<u32>,
    /// Title without the number.
    pub title: String,
    /// How many pieces the shelf holds.
    pub pieces: usize,
}

/// The whole library, read once and answered from memory.
#[derive(Debug, Clone, Default)]
pub struct Library {
    sections: Vec<Section>,
    pieces: BTreeMap<String, Piece>,
    /// Piece ids in reading order: by section, then by title within it. The
    /// order the app walks when it offers what to read next.
    order: Vec<String>,
    /// Where each word stands, rebuilt with the rest.
    index: Index,
}

impl Library {
    /// Reads every markdown file under `root` into a new index.
    ///
    /// Files that cannot be read or parsed are skipped with a warning rather
    /// than failing the whole index: one malformed file should not take the
    /// library down, and the log names it.
    ///
    /// # Errors
    ///
    /// Fails only when `root` itself cannot be listed.
    pub fn load(root: &Path) -> Result<Self> {
        let mut sections = Vec::new();
        let mut pieces = BTreeMap::new();

        let entries = std::fs::read_dir(root).with_context(|| format!("failed to read the library directory {}", root.display()))?;
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        dirs.sort();

        for dir in dirs {
            let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            // A leading underscore marks a directory that lives beside the
            // shelves without being one: the vault ritual keeps the reader's
            // digest, quote book and last export there, and publishing
            // carries it along with everything else.
            if name.starts_with('_') {
                continue;
            }
            let (number, title) = split_section_name(name);
            let id = slug(name);
            let mut count = 0;

            let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
                .with_context(|| format!("failed to read the section directory {}", dir.display()))?
                .filter_map(std::result::Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
                .collect();
            files.sort();

            for file in files {
                match read_piece(&file, &id) {
                    Ok(Some(piece)) => {
                        count += 1;
                        pieces.insert(piece.id.clone(), piece);
                    }
                    // Not a novella: a companion file of the reader's own
                    // notes, or anything else that shares the directory.
                    Ok(None) => tracing::debug!(path = %file.display(), "not a novella; left out of the library"),
                    Err(error) => tracing::warn!(%error, path = %file.display(), "skipping a file that could not be read"),
                }
            }

            if count > 0 {
                sections.push(Section {
                    id,
                    number,
                    title,
                    pieces: count,
                });
            }
        }

        // Numbered sections first, in order; anything unnumbered after them,
        // alphabetically. Reading order follows the same rule.
        sections.sort_by(|a, b| match (a.number, b.number) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.title.cmp(&b.title),
        });

        let order = sections
            .iter()
            .flat_map(|section| {
                let mut ids: Vec<String> = pieces
                    .values()
                    .filter(|piece| piece.section == section.id)
                    .map(|piece| piece.id.clone())
                    .collect();
                ids.sort();
                ids
            })
            .collect();

        Ok(Self::shelved(sections, pieces, order))
    }

    /// A library of pieces already read, put in order.
    fn shelved(sections: Vec<Section>, pieces: BTreeMap<String, Piece>, order: Vec<String>) -> Self {
        let mut library = Self {
            sections,
            pieces,
            order,
            index: Index::default(),
        };
        library.join();
        library.index = Index::of(library.order.iter().filter_map(|id| library.pieces.get(id)));
        library
    }

    /// Works out where every wiki link of the library leads.
    ///
    /// Done here, once, for all of them: the app used to do it, by looking for
    /// a piece whose *title* was the last segment of the path. A link names a
    /// file, the title comes from the frontmatter, and in a library that lets
    /// the two differ the link was drawn as plain text, as if the piece had
    /// never been written.
    fn join(&mut self) {
        // By file name, for a link that names no shelf or one the piece has
        // left; the first in reading order answers for a name used twice.
        let mut by_name: BTreeMap<String, &str> = BTreeMap::new();
        let mut by_title: BTreeMap<&str, &str> = BTreeMap::new();
        for piece in self.order.iter().filter_map(|id| self.pieces.get(id)) {
            by_name.entry(slug(&piece.file)).or_insert(&piece.id);
            by_title.entry(&piece.title).or_insert(&piece.id);
        }

        let mut joined: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for piece in self.pieces.values() {
            let mut links = BTreeMap::new();
            for path in [&piece.paragraphs, &piece.neighbours, &piece.reference]
                .into_iter()
                .flatten()
                .flat_map(|block| inline::parse(block))
                .filter_map(|run| run.link)
            {
                let Some((section, name)) = named_by(&path) else { continue };
                let on_shelf = section.map(|section| format!("{}/{}", slug(section), slug(name)));
                let target = on_shelf
                    .as_deref()
                    .and_then(|id| self.pieces.get(id))
                    .map(|piece| piece.id.as_str())
                    .or_else(|| by_name.get(&slug(name)).copied())
                    .or_else(|| by_title.get(name).copied());
                if let Some(target) = target {
                    links.insert(path, target.to_string());
                }
            }
            if !links.is_empty() {
                joined.insert(piece.id.clone(), links);
            }
        }
        for (id, links) in joined {
            if let Some(piece) = self.pieces.get_mut(&id) {
                piece.links = links;
            }
        }
    }

    /// Every piece with its text, by id.
    pub fn pieces(&self) -> impl Iterator<Item = &Piece> {
        self.pieces.values()
    }

    /// The shelves, in reading order.
    #[must_use]
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// Every piece, in reading order, without text.
    #[must_use]
    pub fn summaries(&self) -> Vec<PieceSummary> {
        self.order.iter().filter_map(|id| self.pieces.get(id)).map(Piece::summary).collect()
    }

    /// The pieces of one shelf, in reading order, without text.
    #[must_use]
    pub fn summaries_in(&self, section: &str) -> Vec<PieceSummary> {
        self.summaries().into_iter().filter(|piece| piece.section == section).collect()
    }

    /// One piece with its text.
    #[must_use]
    pub fn piece(&self, id: &str) -> Option<&Piece> {
        self.pieces.get(id)
    }

    /// A library of pieces given in reading order, for the tests of what is
    /// built on one.
    #[cfg(test)]
    pub(crate) fn of(pieces: Vec<Piece>) -> Self {
        let order = pieces.iter().map(|piece| piece.id.clone()).collect();
        Self::shelved(Vec::new(), pieces.into_iter().map(|piece| (piece.id.clone(), piece)).collect(), order)
    }

    /// The piece at a place in reading order.
    #[must_use]
    pub fn at(&self, place: usize) -> Option<&Piece> {
        self.order.get(place).and_then(|id| self.pieces.get(id))
    }

    /// Where each word of the library stands.
    #[must_use]
    pub const fn index(&self) -> &Index {
        &self.index
    }

    /// The paragraphs of a piece in which a reader's words stand, as the reader
    /// saw them.
    ///
    /// The words come from a selection on the screen, so they are matched
    /// against what the screen showed - markers gone, captions in place of
    /// links, whitespace collapsed - and the paragraph comes back as it is
    /// written, which is what the author can find in the vault. Empty when the
    /// words are not in the published text: corrected since, or a selection
    /// that ran across two paragraphs.
    #[must_use]
    pub fn locate(&self, id: &str, words: &str) -> Vec<Found> {
        let words = inline::collapse(words);
        let Some(piece) = self.pieces.get(id) else {
            return Vec::new();
        };
        if words.is_empty() {
            return Vec::new();
        }
        piece
            .paragraphs
            .iter()
            .enumerate()
            .filter(|(_, block)| inline::collapse(&inline::visible(block)).contains(&words))
            .map(|(paragraph, block)| Found {
                paragraph,
                source: block.clone(),
            })
            .collect()
    }

    /// How many pieces the library holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    /// Whether the library holds nothing. A published directory that indexes to
    /// zero pieces is a real state — an empty stand on its first day.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }
}

/// The shelf and the file a wiki link's path names: its last two segments.
///
/// What stands before them is the author's own layout and says nothing here. A
/// heading or a block after `#` is a place inside the file, and `.md` is how
/// some editors write the same name.
fn named_by(path: &str) -> Option<(Option<&str>, &str)> {
    let path = path.split_once('#').map_or(path, |(file, _)| file);
    let mut segments = path.split('/').map(str::trim).filter(|segment| !segment.is_empty()).rev();
    let name = segments.next()?;
    let name = name.strip_suffix(".md").unwrap_or(name);
    Some((segments.next(), name))
}

/// Splits `19 — Любовь и пары` into `(Some(19), "Любовь и пары")`.
fn split_section_name(name: &str) -> (Option<u32>, String) {
    match name.split_once(SECTION_SEPARATOR) {
        Some((number, title)) => (number.trim().parse().ok(), title.trim().to_string()),
        None => (None, name.trim().to_string()),
    }
}

/// Reads one file into a piece, or `None` when the file is not one.
///
/// A published directory holds more than the library. The ritual that returns
/// the reader's marks to the vault writes a companion file beside each piece -
/// the notes and kept lines belonging to it - and those travel to the stand
/// with everything else. Indexed as pieces, they appeared on the shelf as
/// one-minute novellas with no text, which is what this rules out.
///
/// The test is the `type` in the frontmatter, not the file's name: a name is a
/// convention that shifts, and matching on one would only work until somebody
/// called a companion something else. Anything that does not say it is a
/// novella is left alone - the library is the author's, and a file that has
/// not claimed to belong in it does not.
fn read_piece(path: &Path, section: &str) -> Result<Option<Piece>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    // A paragraph ends at an empty line, and a file saved on Windows writes
    // that line with two characters more. Taken as it stood, the whole piece
    // was one block opened by its heading, and arrived with a title and no
    // text.
    let lines = text.replace("\r\n", "\n");
    let (frontmatter, body) = split_frontmatter(&lines);
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();

    // No `type` at all is a novella: the field arrived after the first pieces
    // were written, and a library that dropped everything older than the
    // convention would be a worse answer than a library that keeps it.
    if let Some(kind) = frontmatter.get("type")
        && kind.trim() != "novella"
    {
        return Ok(None);
    }

    let title = frontmatter
        .get("topic")
        .cloned()
        .or_else(|| first_heading(body))
        .unwrap_or_else(|| stem.to_string());
    let words = frontmatter
        .get("words")
        .and_then(|words| words.parse().ok())
        .unwrap_or_else(|| body.split_whitespace().count());

    let blocks = split_body(body);

    let mut piece = Piece {
        id: format!("{section}/{}", slug(stem)),
        section: section.to_string(),
        title,
        written: frontmatter.get("written").cloned(),
        words,
        rev: String::new(),
        paragraphs: blocks.prose,
        neighbours: blocks.neighbours,
        one_liner: blocks.one_liner,
        song: blocks.song,
        reference: blocks.reference,
        file: stem.to_string(),
        text_digest: String::new(),
        paragraph_digests: Vec::new(),
        source: digest(&text),
        links: BTreeMap::new(),
    };
    piece.stamp()?;
    Ok(Some(piece))
}

/// Splits a file into its frontmatter fields and the rest.
///
/// The frontmatter is YAML in name only: flat `key: value` pairs, which is all
/// the format uses. A real YAML parser would buy nothing here and would have to
/// be kept honest about the same edge cases anyway.
fn split_frontmatter(text: &str) -> (BTreeMap<String, String>, &str) {
    let mut fields = BTreeMap::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text.strip_prefix("---\n") else {
        return (fields, text);
    };
    let Some(end) = rest.find("\n---") else {
        return (fields, text);
    };
    let (block, body) = rest.split_at(end);

    for line in block.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if !value.is_empty() && value != "[]" {
            fields.insert(key.trim().to_string(), value.to_string());
        }
    }

    let body = body.trim_start_matches('\n').strip_prefix("---").unwrap_or(body);
    (fields, body.trim_start_matches('\n'))
}

/// The body, split into what the reading app shows where.
struct Blocks {
    prose: Vec<String>,
    neighbours: Vec<String>,
    one_liner: Option<String>,
    song: Vec<String>,
    reference: Vec<String>,
}

/// Splits the body into prose paragraphs and the four trailing blocks.
///
/// Everything before the first of the trailing headings is prose; the headings
/// themselves are known by name, because the format names them and a piece that
/// invents its own heading should keep it in the prose rather than lose it.
fn split_body(body: &str) -> Blocks {
    let mut prose = Vec::new();
    let mut neighbours = Vec::new();
    let mut one_liner = None;
    let mut song = Vec::new();
    let mut reference = Vec::new();
    let mut current: Option<Tail> = None;

    for block in body.split("\n\n") {
        let block = block.trim();
        if block.is_empty() {
            continue;
        }

        // A horizontal rule separates the moves of a piece; it is punctuation
        // for the eye in a markdown file, not a paragraph. Found by running
        // the server against the real library: every piece carried three of
        // them, and the fixtures had none.
        if block.chars().all(|ch| ch == '-') {
            continue;
        }

        if let Some(opened) = block.strip_prefix("## ").and_then(tail) {
            current = Some(opened);
            continue;
        }

        match current {
            Some(Tail::Neighbours) => neighbours.extend(list_items(block)),
            Some(Tail::OneLiner) => one_liner = Some(strip_emphasis(block)),
            Some(Tail::Song) => song.extend(list_items(block)),
            Some(Tail::Reference) => reference.extend(list_items(block)),
            // The title heading is the file's own name, already carried in
            // `title`; repeating it above the text would be an empty line of
            // display in every piece.
            _ if block.starts_with("# ") => {}
            _ => prose.push(block.to_string()),
        }
    }

    Blocks {
        prose,
        neighbours,
        one_liner,
        song,
        reference,
    }
}

/// The items of a markdown list, without their bullets.
fn list_items(block: &str) -> Vec<String> {
    block
        .lines()
        .filter_map(|line| line.trim().strip_prefix("- "))
        .map(|item| item.trim().to_string())
        .collect()
}

/// Drops the bold markers and the quotation marks the one-liner is written in,
/// and ends it the way a sentence ends.
///
/// The closing quote is not always the last character: the Russian format
/// writes `**«...».**`, so the sentence's full stop sits outside the
/// quotation, while English puts it inside - `**"...."**`. A trim from the
/// ends alone leaves `»` in the middle of the line, which is what a
/// repetition card would then show.
///
/// A line that ends in a question or an exclamation keeps its own mark: a
/// full stop after it would be a second ending.
fn strip_emphasis(block: &str) -> String {
    let line = block.trim().trim_matches('*').trim();
    let line = line.strip_suffix('.').unwrap_or(line);
    let line = unquote(line).trim_end_matches(['.', ' ']);
    if line.ends_with(['?', '!', '\u{2026}']) {
        line.to_string()
    } else {
        format!("{line}.")
    }
}

/// A line without the quotation marks around it, when it is quoted whole.
///
/// Only a line that is one quotation loses its marks. `„и“ и „или“` opens and
/// closes with a quote without being one, and stripping its outer pair leaves
/// `и“ и „или`. When in doubt the marks stay: a card that shows them is right,
/// one that shows half of them is not.
fn unquote(line: &str) -> &str {
    QUOTES
        .iter()
        .find_map(|&(open, close)| {
            let inner = line.strip_prefix(open)?.strip_suffix(close)?;
            encloses(inner, open, close).then_some(inner)
        })
        .map_or(line, str::trim)
}

/// Whether everything between an opening and a closing mark is inside them.
fn encloses(inner: &str, open: char, close: char) -> bool {
    // `"Yes" and "no"`: with the same mark on both sides there is no telling
    // an opening from a closing, and a third one inside is the tell.
    if open == close {
        return !inner.contains(close);
    }
    // With a pair, the marks inside have to nest: a closing mark with nothing
    // open ends the outer quotation before the line does.
    let chars: Vec<char> = inner.chars().collect();
    let mut depth = 0usize;
    for (at, &ch) in chars.iter().enumerate() {
        if ch == open {
            depth += 1;
        } else if ch == close && !inside_a_word(&chars, at) {
            let Some(left) = depth.checked_sub(1) else {
                return false;
            };
            depth = left;
        }
    }
    depth == 0
}

/// Whether the mark at `at` sits between two letters: `don’t` uses the
/// closing single quote as an apostrophe, and a word does not close a quotation.
fn inside_a_word(chars: &[char], at: usize) -> bool {
    let before = at.checked_sub(1).and_then(|i| chars.get(i));
    let after = chars.get(at + 1);
    before.is_some_and(|c| c.is_alphabetic()) && after.is_some_and(|c| c.is_alphabetic())
}

/// The first `# ` heading of a body, if it has one.
fn first_heading(body: &str) -> Option<String> {
    body.lines().find_map(|line| line.strip_prefix("# ")).map(|line| line.trim().to_string())
}

/// A URL-safe id for a file or directory name.
///
/// Cyrillic is transliterated rather than percent-encoded: these ids end up in
/// the address bar of a phone, and `19-lyubov-i-pary` is a link a person can
/// read, while `19-%D0%9B%D1%8E%D0%B1...` is not. The mapping only has to be
/// stable and collision-free within one library, not reversible.
#[must_use]
pub fn slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut dash = false;
    for ch in name.chars() {
        // The soft and hard signs carry no sound and no word boundary: they
        // simply vanish. Treating them as separators put a dash inside a word
        // (`uplotnitel-nye`), which is what the stand's URLs showed.
        if matches!(ch, 'ь' | 'Ь' | 'ъ' | 'Ъ') {
            continue;
        }
        let mapped = transliterate(ch);
        if mapped.is_empty() {
            if !out.is_empty() && !dash {
                out.push('-');
                dash = true;
            }
        } else {
            out.push_str(&mapped);
            dash = false;
        }
    }
    out.trim_matches('-').to_string()
}

/// One character of a name as it appears in an id: latin letters and digits as
/// themselves, Cyrillic transliterated, everything else a separator.
fn transliterate(ch: char) -> String {
    if ch.is_ascii_alphanumeric() {
        return ch.to_ascii_lowercase().to_string();
    }
    let lower = ch.to_lowercase().next().unwrap_or(ch);
    match lower {
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' => "g",
        'д' => "d",
        'е' | 'ё' | 'э' => "e",
        'ж' => "zh",
        'з' => "z",
        'и' => "i",
        // `й` and `ы` are not `и`: collapsing all three turned `пары` into
        // `pari`, which reads as a different word in the address bar.
        'й' | 'ы' => "y",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' => "u",
        'ф' => "f",
        'х' => "h",
        'ц' => "c",
        'ч' => "ch",
        'ш' => "sh",
        'щ' => "sch",
        'ю' => "yu",
        'я' => "ya",
        // The soft and hard signs drop out, like every other character that
        // is not a letter: they carry no sound to transliterate.
        _ => "",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_saved_on_windows_is_the_same_piece() {
        let read = |newline: &str| {
            let dir = library();
            let file = dir.path().join("19 — Любовь и пары/Абеляр и Элоиза.md");
            let text = std::fs::read_to_string(&file).unwrap().replace('\n', newline);
            std::fs::write(&file, text).unwrap();
            Library::load(dir.path()).unwrap().piece("19-lyubov-i-pary/abelyar-i-eloiza").unwrap().clone()
        };
        let (unix, windows) = (read("\n"), read("\r\n"));
        assert_eq!(windows.paragraphs, ["Париж, около 1132 года.", "Второй абзац."]);
        assert_eq!(windows.rev, unix.rev, "the devices would fetch the same text again");
    }

    /// A library laid out the way a published one is.
    fn library() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let section = dir.path().join("19 — Любовь и пары");
        std::fs::create_dir_all(&section).unwrap();
        std::fs::write(
            section.join("Абеляр и Элоиза.md"),
            "---\ntype: novella\nsection: 19 — Любовь и пары\ntopic: Абеляр и Элоиза\nwritten: 2026-09-01\nwords: 1012\nsource: \"\"\nsongs: []\n---\n\n# Абеляр и Элоиза\n\nПариж, около 1132 года.\n\nВторой абзац.\n\n## Соседи\n\n- Орфей и Эвридика — другая пара.\n- Данте и Беатриче — любовь в тексте.\n\n## Одной строкой\n\n**«Ради него, а не ради Бога».**\n\n## Для песни\n\n- **Ситуация:** она осталась.\n- **Образ:** покрывало у алтаря.\n\n## Справка\n\n- **Что это:** исторические лица и корпус писем.\n- **Область:** средневековая философия.\n- **Статус:** подлинность переписки спорна.\n",
        )
        .unwrap();

        // No `type` at all: the field arrived after the first pieces were
        // written, and those are still novellas.
        let second = dir.path().join("02 — История");
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(
            second.join("Год без лета.md"),
            "---\ntopic: Год без лета\nwords: 953\n---\n\n# Год без лета\n\nИюнь 1816 года.\n",
        )
        .unwrap();

        // The companion file the vault ritual writes beside a piece. It lives
        // in the same directory and is published with everything else.
        std::fs::write(
            second.join("Год без лета — заметки.md"),
            "---\ntype: reading-notes\nproject: rhapsod\nnovella: Год без лета\npiece_id: 02-istoriya/god-bez-leta\n---\n\n# Год без лета — заметки\n\n**Прочитано:** 02.09.2026\n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn a_companion_file_is_not_a_novella() {
        // The ritual that returns the reader's marks writes these beside each
        // piece, and publishing carries them to the stand. Indexed as pieces,
        // they appeared on the shelf as one-minute novellas with no text -
        // which is what the owner saw, and what tests did not.
        let dir = library();
        let lib = Library::load(dir.path()).expect("the library should load");

        let summaries = lib.summaries();
        let titles: Vec<&str> = summaries.iter().map(|piece| piece.title.as_str()).collect();
        assert!(
            !titles.iter().any(|title| title.contains("заметки")),
            "a companion file was indexed as a novella: {titles:?}"
        );
        assert_eq!(lib.len(), 2, "the library should hold the two novellas and nothing else");

        // The shelf counter has to agree: a count that included companions
        // would say three pieces on a shelf holding one.
        let shelf = lib.sections().iter().find(|section| section.id == "02-istoriya").expect("the shelf");
        assert_eq!(shelf.pieces, 1, "the shelf counted something that is not a piece");
    }

    #[test]
    fn a_link_leads_to_the_file_it_names() {
        // A link names a file and a title comes from the frontmatter. In a
        // library that lets the two differ, looking for the title left a
        // third of the links standing as plain text.
        let dir = tempfile::tempdir().unwrap();
        let write = |shelf: &str, name: &str, topic: &str, tail: &str| {
            let shelf = dir.path().join(shelf);
            std::fs::create_dir_all(&shelf).unwrap();
            std::fs::write(shelf.join(format!("{name}.md")), format!("---\ntopic: {topic}\n---\n\nText.\n\n{tail}")).unwrap();
        };
        write("02 — История", "Тесла", "Никола Тесла и голуби", "");
        write("06 — Личности", "Тесла", "Человек, который дал ток", "");
        write("06 — Личности", "Эдисон", "Изобретатель лампочки", "");
        write(
            "19 — Письма",
            "Маяк",
            "Письма с маяка",
            "## Соседи\n\n\
             - [[Library/02 — История/Тесла|Тесла]] — и [[Library/06 — Личности/Тесла|другой]].\n\
             - [[Library/02 — История/Эдисон|переехал на другую полку]].\n\
             - [[Эдисон#Лампа|только имя]].\n\
             - [[Library/06 — Личности/Эдисон.md|с расширением]].\n\
             - [[Письма с маяка|по заголовку]].\n\
             - [[Library/02 — История/Не написано|ещё нет]].\n",
        );
        let lib = Library::load(dir.path()).unwrap();
        let links = &lib.piece("19-pisma/mayak").expect("the piece").links;
        let to = |path: &str| links.get(path).map(String::as_str);
        assert_eq!(to("Library/02 — История/Тесла"), Some("02-istoriya/tesla"));
        assert_eq!(
            to("Library/06 — Личности/Тесла"),
            Some("06-lichnosti/tesla"),
            "the shelf decides between two files of one name"
        );
        assert_eq!(
            to("Library/02 — История/Эдисон"),
            Some("06-lichnosti/edison"),
            "a piece moved to another shelf is still that piece"
        );
        assert_eq!(to("Эдисон#Лампа"), Some("06-lichnosti/edison"));
        assert_eq!(to("Library/06 — Личности/Эдисон.md"), Some("06-lichnosti/edison"));
        assert_eq!(to("Письма с маяка"), Some("19-pisma/mayak"));
        assert_eq!(links.len(), 6, "a topic not written yet is not a link: {links:?}");
    }

    #[test]
    fn a_piece_with_no_type_is_still_a_novella() {
        // The field arrived after the first pieces were written; dropping
        // everything older than the convention would be a worse answer than
        // keeping it.
        let dir = library();
        let lib = Library::load(dir.path()).expect("the library should load");
        assert!(lib.piece("02-istoriya/god-bez-leta").is_some(), "a piece without a type was dropped");
    }

    #[test]
    fn reads_sections_in_their_numbered_order() {
        let dir = library();
        let lib = Library::load(dir.path()).expect("the library should load");

        let ids: Vec<&str> = lib.sections().iter().map(|section| section.id.as_str()).collect();
        assert_eq!(
            ids,
            ["02-istoriya", "19-lyubov-i-pary"],
            "sections are ordered by their number, not alphabetically"
        );
        assert_eq!(lib.sections()[0].title, "История", "the number is not part of the title");
        assert_eq!(lib.sections()[0].number, Some(2));
        assert_eq!(lib.len(), 2);
    }

    #[test]
    fn a_piece_carries_its_frontmatter_and_its_prose() {
        let dir = library();
        let lib = Library::load(dir.path()).expect("the library should load");
        let piece = lib.piece("19-lyubov-i-pary/abelyar-i-eloiza").expect("the piece should be indexed");

        assert_eq!(piece.title, "Абеляр и Элоиза");
        assert_eq!(piece.written.as_deref(), Some("2026-09-01"));
        assert_eq!(piece.words, 1012, "the declared word count is used as written");
        assert_eq!(piece.paragraphs, ["Париж, около 1132 года.", "Второй абзац."]);
    }

    /// A piece whose prose carries every kind of marker the format has.
    fn marked_up() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let shelf = dir.path().join("30 — Sport");
        std::fs::create_dir_all(&shelf).unwrap();
        std::fs::write(
            shelf.join("Curling.md"),
            "---\ntopic: Curling\n---\n\n# Curling\n\nSpun clockwise, it drifts **to the right**. On the\nice the drops are called *pebble*.\n\nThe stone listens to the ice, not to you. See [[30 — Sport/Marathon|the marathon]].\n\nAnd once more: the stone listens to the ice.\n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn a_readers_words_are_found_across_a_strong_marker() {
        // The selection the reader made on the stand: half plain, half bold.
        let dir = marked_up();
        let lib = Library::load(dir.path()).unwrap();
        let found = lib.locate("30-sport/curling", "it drifts to the right");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].paragraph, 0);
        assert!(
            found[0].source.contains("**to the right**"),
            "the paragraph came back without its markers: {:?}",
            found[0].source
        );
    }

    #[test]
    fn a_readers_words_are_found_across_emphasis_a_line_break_and_a_link() {
        let dir = marked_up();
        let lib = Library::load(dir.path()).unwrap();
        // A soft line break in the file is a space on the screen.
        assert_eq!(lib.locate("30-sport/curling", "On the ice the drops are called pebble.").len(), 1);
        let found = lib.locate("30-sport/curling", "See the marathon.");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].paragraph, 1);
    }

    #[test]
    fn words_that_stand_twice_are_found_twice() {
        let dir = marked_up();
        let lib = Library::load(dir.path()).unwrap();
        let found = lib.locate("30-sport/curling", "the stone listens to the ice");
        assert_eq!(
            found.iter().map(|found| found.paragraph).collect::<Vec<_>>(),
            [2],
            "case matters: one paragraph says `The stone`"
        );
        assert_eq!(lib.locate("30-sport/curling", "stone listens to the ice").len(), 2);
    }

    #[test]
    fn words_that_are_gone_are_not_found() {
        let dir = marked_up();
        let lib = Library::load(dir.path()).unwrap();
        assert!(
            lib.locate("30-sport/curling", "drifts to the left").is_empty(),
            "words that are not in the text were found"
        );
        assert!(lib.locate("30-sport/curling", "   ").is_empty(), "blank words matched every paragraph");
        assert!(
            lib.locate("30-sport/no-such-piece", "the ice").is_empty(),
            "a piece that does not exist had paragraphs"
        );
    }

    #[test]
    fn the_api_sends_prose_as_runs_of_text() {
        let dir = marked_up();
        let lib = Library::load(dir.path()).unwrap();
        let json = serde_json::to_value(lib.piece("30-sport/curling").unwrap()).unwrap();
        assert_eq!(json["paragraphs"][0][1], serde_json::json!({ "text": "to the right", "strong": true }));
        assert_eq!(json["paragraphs"][0][3], serde_json::json!({ "text": "pebble", "em": true }));
        assert_eq!(
            json["paragraphs"][1][1],
            serde_json::json!({ "text": "the marathon", "link": "30 — Sport/Marathon" })
        );
    }

    #[test]
    fn the_reference_block_is_its_own_block() {
        // The format grew a tenth move on 2026-09-03, and an unknown heading
        // does not fail loudly: its lines simply continue whichever block came
        // before it. On the stand that showed as a reference glued to the end
        // of the song seed, which is the opposite kind of text - the seed is
        // the author's workbench, the reference is for the reader.
        let dir = library();
        let lib = Library::load(dir.path()).expect("the library should load");
        let piece = lib.piece("19-lyubov-i-pary/abelyar-i-eloiza").unwrap();

        assert_eq!(piece.reference.len(), 3, "every line of the block is kept");
        assert!(piece.reference[0].starts_with("**Что это:**"));
        assert_eq!(piece.song.len(), 2, "the reference must not be swallowed by the song seed above it");
        assert!(
            piece.paragraphs.iter().all(|paragraph| !paragraph.contains("Справка")),
            "the reference leaked into the prose"
        );
    }

    #[test]
    fn the_trailing_blocks_are_lifted_out_of_the_prose() {
        // The reading app sets them apart: neighbours are links, the one-liner
        // is a repetition card, and the song seed is the author's workbench.
        let dir = library();
        let lib = Library::load(dir.path()).expect("the library should load");
        let piece = lib.piece("19-lyubov-i-pary/abelyar-i-eloiza").unwrap();

        assert_eq!(piece.neighbours.len(), 2);
        assert!(piece.neighbours[0].starts_with("Орфей и Эвридика"));
        assert_eq!(piece.one_liner.as_deref(), Some("Ради него, а не ради Бога."));
        assert_eq!(piece.song.len(), 2);
        assert!(
            piece.paragraphs.iter().all(|paragraph| !paragraph.contains("Соседи")),
            "a trailing block leaked into the prose"
        );
    }

    /// A piece written in English, the way the format reads in that language.
    fn english_piece(headings: [&str; 4]) -> tempfile::TempDir {
        let [neighbours, one_liner, song, reference] = headings;
        let dir = tempfile::tempdir().unwrap();
        let section = dir.path().join("19 — Letters");
        std::fs::create_dir_all(&section).unwrap();
        std::fs::write(
            section.join("The Lighthouse Letters.md"),
            format!(
                "---\ntype: novella\ntopic: The Lighthouse Letters\n---\n\n# The Lighthouse Letters\n\nA rock off the coast, 1888.\n\n## {neighbours}\n\n- The Salt Road — distance in another unit.\n\n## {one_liner}\n\n**\"The lamp was for ships. She lit it for him.\"**\n\n## {song}\n\n- **Image:** the lamp at dawn.\n\n## {reference}\n\n- **What it is:** an invented keeper.\n"
            ),
        )
        .unwrap();
        dir
    }

    #[test]
    fn the_trailing_blocks_are_known_by_their_english_names_too() {
        // The product is English and the format was born Russian: an English
        // library's `## Neighbours` stayed in the prose as an ordinary
        // heading, and its one-liner never reached a repetition card.
        let dir = english_piece(["Neighbours", "In one line", "Song seed", "Reference"]);
        let lib = Library::load(dir.path()).unwrap();
        let piece = lib.piece("19-letters/the-lighthouse-letters").expect("the piece should be indexed");

        assert_eq!(piece.paragraphs, ["A rock off the coast, 1888."], "a trailing block leaked into the prose");
        assert_eq!(piece.neighbours, ["The Salt Road — distance in another unit."]);
        assert_eq!(piece.one_liner.as_deref(), Some("The lamp was for ships. She lit it for him."));
        assert_eq!(piece.song, ["**Image:** the lamp at dawn."]);
        assert_eq!(piece.reference, ["**What it is:** an invented keeper."]);
    }

    #[test]
    fn a_trailing_heading_is_matched_whatever_its_case_or_spelling() {
        // Title case is how English writes a heading, and American spelling
        // drops a letter; neither is a different block.
        let dir = english_piece(["Neighbors", "In One Line", "SONG SEED", "reference"]);
        let lib = Library::load(dir.path()).unwrap();
        let piece = lib.piece("19-letters/the-lighthouse-letters").unwrap();

        assert_eq!(piece.paragraphs.len(), 1, "a heading in another case stayed in the prose");
        assert_eq!(piece.neighbours.len(), 1);
        assert!(piece.one_liner.is_some());
        assert_eq!(piece.song.len(), 1);
        assert_eq!(piece.reference.len(), 1);
    }

    #[test]
    fn a_one_liner_loses_its_quotation_marks_in_any_language() {
        // Russian puts the full stop outside the quotation, English inside;
        // a card showing a stray quote mark or two full stops is what either
        // left behind when only one of them was known.
        assert_eq!(strip_emphasis("**«Ради него, а не ради Бога».**"), "Ради него, а не ради Бога.");
        assert_eq!(strip_emphasis("**\"The lamp was for ships.\"**"), "The lamp was for ships.");
        assert_eq!(strip_emphasis("**\u{201c}The lamp was for ships.\u{201d}**"), "The lamp was for ships.");
        assert_eq!(strip_emphasis("**\u{2018}The lamp was for ships\u{2019}.**"), "The lamp was for ships.");
        assert_eq!(strip_emphasis("**The lamp was for ships**"), "The lamp was for ships.");
    }

    #[test]
    fn a_one_liner_that_asks_keeps_its_question_mark() {
        // A full stop after a question is a second ending to one sentence.
        assert_eq!(strip_emphasis("**«Кто зажёг лампу?»**"), "Кто зажёг лампу?");
        assert_eq!(strip_emphasis("**\"Who lit the lamp?\"**"), "Who lit the lamp?");
        assert_eq!(strip_emphasis("**«Не гаси!»**"), "Не гаси!");
    }

    #[test]
    fn an_apostrophe_at_the_end_of_a_line_is_part_of_a_word() {
        // Only a line that opens with a quote closes one; the keepers' lamp
        // is not a quotation.
        assert_eq!(strip_emphasis("**It was the keepers\u{2019}**"), "It was the keepers\u{2019}.");
    }

    #[test]
    fn two_quotations_on_one_line_are_not_one() {
        assert_eq!(strip_emphasis("**\"Yes\" and \"no\"**"), "\"Yes\" and \"no\".");
        // With a pair of marks the line still opens and closes with a quote;
        // stripping that pair would leave `и“ и „или`.
        assert_eq!(strip_emphasis("**„и“ и „или“**"), "„и“ и „или“.");
        assert_eq!(strip_emphasis("**«Да» и «нет»**"), "«Да» и «нет».");
    }

    #[test]
    fn a_quotation_inside_a_quotation_keeps_its_own_marks() {
        assert_eq!(strip_emphasis("**«Слово „лампа“ — не про свет»**"), "Слово „лампа“ — не про свет.");
        assert_eq!(strip_emphasis("**«Он сказал «нет»»**"), "Он сказал «нет».");
    }

    #[test]
    fn an_apostrophe_inside_a_quotation_does_not_close_it() {
        assert_eq!(strip_emphasis("**\u{2018}Don\u{2019}t put it out\u{2019}**"), "Don\u{2019}t put it out.");
        // `keepers’ lamp` cannot be told from a closing quote, and when in
        // doubt the marks stay.
        assert_eq!(
            strip_emphasis("**\u{2018}The keepers\u{2019} lamp\u{2019}**"),
            "\u{2018}The keepers\u{2019} lamp\u{2019}."
        );
    }

    #[test]
    fn a_horizontal_rule_is_not_a_paragraph() {
        // The format separates the moves of a piece with `---`; those are
        // punctuation in the file, and a reader should never see one as a
        // line of text.
        let dir = tempfile::tempdir().unwrap();
        let section = dir.path().join("01 — Раздел");
        std::fs::create_dir_all(&section).unwrap();
        std::fs::write(
            section.join("Тема.md"),
            "---
topic: Тема
---

# Тема

Первый.

---

Второй.
",
        )
        .unwrap();

        let lib = Library::load(dir.path()).unwrap();
        let piece = lib.piece("01-razdel/tema").expect("the piece should be indexed");
        assert_eq!(piece.paragraphs, ["Первый.", "Второй."], "a separator leaked into the prose");
    }

    #[test]
    fn the_title_heading_is_not_repeated_in_the_prose() {
        // It is already the piece's title; showing it again would be an empty
        // line of display in every piece.
        let dir = library();
        let lib = Library::load(dir.path()).expect("the library should load");
        let piece = lib.piece("02-istoriya/god-bez-leta").unwrap();
        assert_eq!(piece.paragraphs, ["Июнь 1816 года."]);
    }

    #[test]
    fn ids_are_readable_in_an_address_bar() {
        assert_eq!(slug("19 — Любовь и пары"), "19-lyubov-i-pary");
        assert_eq!(slug("Кейдж и 4′33″"), "keydzh-i-4-33");
        assert_eq!(slug("  Ёж  "), "ezh");
        assert_eq!(slug("Пары"), "pary", "й and ы are not и");
        // A soft sign is silent, not a word break: it must not leave a dash
        // in the middle of a word.
        assert_eq!(slug("Уплотнительные кольца"), "uplotnitelnye-kolca");
    }

    #[test]
    fn a_file_that_cannot_be_parsed_does_not_take_the_library_down() {
        // One malformed file is a content problem; the rest of the library
        // still has to be readable.
        let dir = library();
        std::fs::write(dir.path().join("19 — Любовь и пары/Пустая.md"), "").unwrap();
        let lib = Library::load(dir.path()).expect("the library should still load");
        assert_eq!(lib.len(), 3, "an empty file is a piece with no text, not a failure");
    }

    #[test]
    fn an_empty_directory_is_a_library_with_nothing_in_it() {
        // A stand on its first day: no content published yet, and the server
        // has to answer rather than refuse to start.
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::load(dir.path()).expect("an empty directory is a valid library");
        assert!(lib.is_empty());
        let left = lib.sections();
        assert!(left.is_empty(), "expected nothing, got {left:?}");
    }

    #[test]
    fn a_section_with_no_pieces_is_not_a_shelf() {
        // Empty section directories exist in a vault the moment a section is
        // created; a shelf with nothing on it is noise in the app.
        let dir = library();
        std::fs::create_dir_all(dir.path().join("26 — Символы")).unwrap();
        let lib = Library::load(dir.path()).unwrap();
        assert_eq!(lib.sections().len(), 2, "an empty directory became a shelf");
    }

    #[test]
    fn a_directory_behind_an_underscore_is_not_a_shelf() {
        // The reader's own files travel with the library. A digest without a
        // `type` would read as a novella, so the directory itself is what
        // keeps them off the shelves - not the care of whoever wrote them.
        let dir = library();
        let reader = dir.path().join("_Reader");
        std::fs::create_dir_all(&reader).unwrap();
        std::fs::write(reader.join("Quote book.md"), "# Quote book\n\n> A kept line.\n").unwrap();
        let lib = Library::load(dir.path()).unwrap();
        assert_eq!(lib.sections().len(), 2, "the reader's directory became a shelf");
        assert_eq!(lib.len(), 2, "a file of the reader's became a piece");
    }

    #[test]
    fn reading_order_walks_sections_in_order() {
        let dir = library();
        let lib = Library::load(dir.path()).unwrap();
        let summaries = lib.summaries();
        let ids: Vec<&str> = summaries.iter().map(|piece| piece.id.as_str()).collect();
        assert_eq!(ids, ["02-istoriya/god-bez-leta", "19-lyubov-i-pary/abelyar-i-eloiza"]);
    }

    #[test]
    fn summaries_carry_no_text() {
        // The list of a section is fetched on a phone over a home network;
        // shipping every paragraph with it would make the first screen wait
        // for the whole library.
        let dir = library();
        let lib = Library::load(dir.path()).unwrap();
        let summary = &lib.summaries_in("19-lyubov-i-pary")[0];
        assert_eq!(summary.title, "Абеляр и Элоиза");
        assert_eq!(summary.one_liner.as_deref(), Some("Ради него, а не ради Бога."));
    }
}
