//! Which version of a piece is which.
//!
//! The library is files and carries no history: publishing copies every one of
//! them afresh, so neither the stand nor a phone could tell a piece rewritten
//! yesterday from one untouched since May. Three questions wait on that - did
//! this change after I read it, is the copy in my pocket the current one, and
//! what did the publication I just made change. All three are answered by
//! recognising a text, which takes a digest of it and nothing more (ADR 0008).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use anyhow::{Context, Result};
use serde::Serialize;
use sqlx::SqlitePool;

use crate::library::{Library, Piece};

/// A digest of a text: FNV-1a, 64 bits, as sixteen hex digits.
///
/// Written out because the standard library's hasher may change its answers
/// with any release and these are kept in a database for years. Not a defence
/// against anybody: it tells apart two versions of one piece, both written by
/// the author.
#[must_use]
pub fn digest(text: &str) -> String {
    let hash = text
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

/// Paragraphs of the piece as it stands that were not in the version whose
/// digests are given.
///
/// Compared as a bag rather than line against line: a paragraph added at the
/// top moves every one below it, and none of those changed. One that was there
/// once and is there twice has one new occurrence, the later.
#[must_use]
pub fn differing(piece: &Piece, then: &str) -> Vec<usize> {
    let mut known: HashMap<&str, usize> = HashMap::new();
    for digest in then.split_whitespace() {
        *known.entry(digest).or_default() += 1;
    }
    piece
        .paragraph_digests
        .iter()
        .enumerate()
        .filter(|(_, digest)| {
            known.get_mut(digest.as_str()).is_none_or(|left| {
                let used_up = *left == 0;
                *left = left.saturating_sub(1);
                used_up
            })
        })
        .map(|(paragraph, _)| paragraph)
        .collect()
}

/// A piece that arrived.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Added {
    pub id: String,
    pub title: String,
}

/// A piece that is not what it was.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Changed {
    pub id: String,
    pub title: String,
    /// Whether the change is in what a reader reads, rather than in the
    /// neighbours, the song seed or the declared fields.
    pub text: bool,
    /// How many of its paragraphs are new or rewritten.
    pub paragraphs: usize,
    /// How many paragraphs it has.
    pub of: usize,
}

/// A piece whose file was renamed: the text of one that left, under a new id.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Moved {
    pub from: String,
    pub to: String,
}

/// What differs between the library the stand served and the one it serves.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Publication {
    pub added: Vec<Added>,
    pub changed: Vec<Changed>,
    pub moved: Vec<Moved>,
    /// Ids of the pieces that left.
    pub gone: Vec<String>,
    /// Whether there was nothing to compare with: the first library this
    /// database has seen, whose every piece would otherwise be "new".
    #[serde(skip)]
    pub first: bool,
}

/// How many of each, for a caller who is not told the names.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct Counts {
    pub added: usize,
    pub changed: usize,
    pub moved: usize,
    pub gone: usize,
}

impl Publication {
    #[must_use]
    pub const fn counts(&self) -> Counts {
        Counts {
            added: self.added.len(),
            changed: self.changed.len(),
            moved: self.moved.len(),
            gone: self.gone.len(),
        }
    }

    /// The publication as a person reads it, a line for each piece.
    #[must_use]
    pub fn named(&self) -> String {
        let mut text = String::new();
        // Writing to a string does not fail.
        for piece in &self.added {
            let _ = writeln!(text, "new      {} - {}", piece.id, piece.title);
        }
        for piece in &self.changed {
            let what = match (piece.text, piece.paragraphs) {
                (false, _) => "not the text".to_string(),
                (true, 0) => "the text, no new paragraph".to_string(),
                (true, changed) if changed >= piece.of => "rewritten".to_string(),
                (true, changed) => format!("{changed} of {} paragraphs", piece.of),
            };
            let _ = writeln!(text, "changed  {} - {} ({what})", piece.id, piece.title);
        }
        for piece in &self.moved {
            let _ = writeln!(
                text,
                "renamed  {} -> {}: what was read and noted stays under the old name",
                piece.from, piece.to
            );
        }
        for id in &self.gone {
            let _ = writeln!(text, "gone     {id}");
        }
        text
    }

    /// The publication in one line, without a name in it.
    #[must_use]
    pub fn summary(&self) -> String {
        if self.first {
            return "the first library this stand has seen; the next publication is compared with it".to_string();
        }
        let counts = self.counts();
        let parts: Vec<String> = [
            (counts.added, "new"),
            (counts.changed, "changed"),
            (counts.moved, "renamed"),
            (counts.gone, "gone"),
        ]
        .into_iter()
        .filter(|&(count, _)| count > 0)
        .map(|(count, word)| format!("{count} {word}"))
        .collect();
        if parts.is_empty() {
            "nothing changed since the last publication".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// A version of a piece as the database keeps it.
#[derive(sqlx::FromRow)]
struct Kept {
    piece_id: String,
    rev: String,
    text: String,
    paragraphs: String,
    source: String,
}

/// Records the library now being served, and says how it differs from the one
/// served before.
///
/// Compared with the database rather than with the index in memory: a stand
/// restarted between two publications - by an update, usually - would
/// otherwise have nothing to compare with and call the difference nothing.
///
/// Pieces finished without a word about which text it was are taken to have
/// been read as they stand now, so a change is seen from here on.
///
/// A file that is the same and reads differently is this release's doing, not
/// the author's: the devices fetch the piece again, and neither the reader
/// nor whoever publishes is told of a change.
///
/// # Errors
///
/// Fails when the database rejects a statement; nothing is recorded then.
pub async fn settle(pool: &SqlitePool, library: &Library) -> Result<Publication> {
    // Taken for writing from the start: two publications settled at once
    // would both compare with the same past and both report it.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.context("failed to start recording the library")?;

    let before: Vec<Kept> = sqlx::query_as("SELECT piece_id, rev, text, paragraphs, source FROM revisions WHERE current = 1")
        .fetch_all(&mut *tx)
        .await
        .context("failed to read the library served before")?;
    // Asked of the whole record and not of `before`: a stand emptied by a
    // publication from the wrong directory has no library to compare with, and
    // the one that follows it is not the first.
    let first = before.is_empty()
        && !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM revisions)")
            .fetch_one(&mut *tx)
            .await
            .context("failed to look for libraries served before")?;
    let before: BTreeMap<String, Kept> = before.into_iter().map(|kept| (kept.piece_id.clone(), kept)).collect();

    let mut publication = Publication {
        first,
        ..Publication::default()
    };
    for piece in library.pieces() {
        let known = before.get(&piece.id);
        if known.is_some_and(|kept| kept.rev == piece.rev) {
            continue;
        }
        if let Some(kept) = known.filter(|kept| kept.source == piece.source) {
            sqlx::query("UPDATE reading_state SET read_text = ? WHERE piece_id = ? AND read_text = ?")
                .bind(&piece.text_digest)
                .bind(&piece.id)
                .bind(&kept.text)
                .execute(&mut *tx)
                .await
                .with_context(|| format!("failed to carry over which text of {} was read", piece.id))?;
        } else if let Some(kept) = known {
            publication.changed.push(Changed {
                id: piece.id.clone(),
                title: piece.title.clone(),
                text: kept.text != piece.text_digest,
                paragraphs: differing(piece, &kept.paragraphs).len(),
                of: piece.paragraphs.len(),
            });
        } else if !first {
            publication.added.push(Added {
                id: piece.id.clone(),
                title: piece.title.clone(),
            });
        }
        sqlx::query("UPDATE revisions SET current = 0 WHERE piece_id = ? AND current = 1")
            .bind(&piece.id)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("failed to retire the last version of {}", piece.id))?;
        // A text put back the way it was is a version already known.
        sqlx::query(
            "INSERT INTO revisions (piece_id, rev, text, paragraphs, source) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (piece_id, rev) DO UPDATE
                SET current = 1,
                    seen_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        )
        .bind(&piece.id)
        .bind(&piece.rev)
        .bind(&piece.text_digest)
        .bind(piece.paragraph_digests.join(" "))
        .bind(&piece.source)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to record the version of {}", piece.id))?;
    }

    for (id, kept) in &before {
        if library.piece(id).is_some() {
            continue;
        }
        sqlx::query("UPDATE revisions SET current = 0 WHERE piece_id = ? AND current = 1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("failed to retire {id}"))?;
        // The same text under another name is a file renamed, and the one
        // thing its author has to hear is that the reader's side stays under
        // the old id.
        let renamed = publication
            .added
            .iter()
            .position(|added| library.piece(&added.id).is_some_and(|piece| piece.text_digest == kept.text));
        match renamed {
            Some(at) => {
                let added = publication.added.remove(at);
                publication.moved.push(Moved {
                    from: id.clone(),
                    to: added.id,
                });
            }
            None => publication.gone.push(id.clone()),
        }
    }

    sqlx::query(
        "UPDATE reading_state
            SET read_text = (SELECT text FROM revisions WHERE revisions.piece_id = reading_state.piece_id AND current = 1)
          WHERE status = 'read' AND read_text IS NULL",
    )
    .execute(&mut *tx)
    .await
    .context("failed to note which text was read")?;

    tx.commit().await.context("failed to finish recording the library")?;
    Ok(publication)
}

/// The digest of the text a device had on its screen, from the version it
/// names; the text served now when it names none, or one never served here.
///
/// # Errors
///
/// Fails when the database cannot be read.
pub async fn text_of(pool: &SqlitePool, piece: &Piece, rev: Option<&str>) -> Result<String> {
    let Some(rev) = rev.filter(|rev| *rev != piece.rev) else {
        return Ok(piece.text_digest.clone());
    };
    let kept: Option<(String, String)> = sqlx::query_as("SELECT text, source FROM revisions WHERE piece_id = ? AND rev = ?")
        .bind(&piece.id)
        .bind(rev)
        .fetch_optional(pool)
        .await
        .context("failed to look up the version that was read")?;
    // The same file read by an earlier release is the text being served.
    Ok(kept
        .filter(|(_, source)| *source != piece.source)
        .map_or_else(|| piece.text_digest.clone(), |(text, _)| text))
}

/// For each finished piece whose text is not the one that was read, the
/// paragraphs that differ.
///
/// An empty list is a change with no paragraph to point at: something was
/// removed, the line to remember was rewritten, or the version that was read
/// is not on record - on a stand restored from an export, say.
///
/// # Errors
///
/// Fails when the database cannot be read.
pub async fn changed_since_read(pool: &SqlitePool, library: &Library) -> Result<BTreeMap<String, Vec<usize>>> {
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT reading_state.piece_id, reading_state.read_text, min(revisions.paragraphs)
           FROM reading_state
           LEFT JOIN revisions ON revisions.piece_id = reading_state.piece_id
                              AND revisions.text = reading_state.read_text
          WHERE reading_state.status = 'read' AND reading_state.read_text IS NOT NULL
          GROUP BY reading_state.piece_id",
    )
    .fetch_all(pool)
    .await
    .context("failed to read which texts were read")?;

    Ok(rows
        .into_iter()
        .filter_map(|(id, read, paragraphs)| {
            let piece = library.piece(&id)?;
            if piece.text_digest == read {
                return None;
            }
            let differ = paragraphs.map(|then| differing(piece, &then)).unwrap_or_default();
            Some((id, differ))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::progress;

    async fn pool() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        pool
    }

    /// Writes one piece the way a published library holds it.
    fn write(root: &Path, shelf: &str, name: &str, prose: &str, tail: &str) {
        let dir = root.join(shelf);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{name}.md")),
            format!("---\ntopic: The {name}\nwords: 9\n---\n\n# {name}\n\n{prose}\n\n{tail}"),
        )
        .unwrap();
    }

    fn load(root: &Path) -> Library {
        Library::load(root).expect("the library should load")
    }

    #[test]
    fn the_digest_is_the_published_one() {
        // The function is kept in a database for years; these are the values
        // its authors publish for it.
        assert_eq!(digest(""), "cbf29ce484222325");
        assert_eq!(digest("a"), "af63dc4c8601ec8c");
        assert_eq!(digest("foobar"), "85944171f73967e8");
    }

    #[tokio::test]
    async fn a_neighbour_added_is_not_a_text_changed() {
        // The library grows by adding neighbours to pieces long since read.
        // The device has to fetch the piece again; the reader has not to.
        let (pool, root) = (pool().await, tempfile::tempdir().unwrap());
        write(root.path(), "02 — History", "Salt Road", "The caravan left.", "");
        settle(&pool, &load(root.path())).await.unwrap();
        progress::set_read(&pool, "02-history/salt-road", true, None, None).await.unwrap();
        settle(&pool, &load(root.path())).await.unwrap();

        write(root.path(), "02 — History", "Salt Road", "The caravan left.", "## Neighbours\n\n- The well.\n");
        let library = load(root.path());
        let publication = settle(&pool, &library).await.unwrap();
        assert_eq!(publication.changed.len(), 1, "the piece is sent differently and has to be fetched again");
        assert!(!publication.changed[0].text);
        assert!(publication.named().contains("(not the text)"), "{}", publication.named());
        assert!(
            changed_since_read(&pool, &library).await.unwrap().is_empty(),
            "a neighbour was taken for a rewrite"
        );
    }

    #[tokio::test]
    async fn markup_and_line_breaks_are_not_a_change_of_text() {
        let (pool, root) = (pool().await, tempfile::tempdir().unwrap());
        write(root.path(), "02 — History", "Salt Road", "The caravan left\nat dawn.", "");
        settle(&pool, &load(root.path())).await.unwrap();
        progress::set_read(&pool, "02-history/salt-road", true, None, None).await.unwrap();
        settle(&pool, &load(root.path())).await.unwrap();

        write(root.path(), "02 — History", "Salt Road", "The **caravan** left at dawn.", "");
        let library = load(root.path());
        settle(&pool, &library).await.unwrap();
        assert!(changed_since_read(&pool, &library).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_paragraph_added_at_the_top_is_the_only_one_that_changed() {
        let (pool, root) = (pool().await, tempfile::tempdir().unwrap());
        write(root.path(), "02 — History", "Salt Road", "One.\n\nTwo.\n\nTwo.", "");
        settle(&pool, &load(root.path())).await.unwrap();
        progress::set_read(&pool, "02-history/salt-road", true, None, None).await.unwrap();
        settle(&pool, &load(root.path())).await.unwrap();

        write(root.path(), "02 — History", "Salt Road", "Zero.\n\nOne.\n\nTwo.\n\nTwo.\n\nTwo.", "");
        let library = load(root.path());
        settle(&pool, &library).await.unwrap();
        let changed = changed_since_read(&pool, &library).await.unwrap();
        assert_eq!(changed["02-history/salt-road"], [0, 4], "the added paragraph, and the third of a pair");

        // A paragraph taken out is a change with nowhere to point.
        write(root.path(), "02 — History", "Salt Road", "One.\n\nTwo.", "");
        let library = load(root.path());
        settle(&pool, &library).await.unwrap();
        assert_eq!(changed_since_read(&pool, &library).await.unwrap()["02-history/salt-road"], [] as [usize; 0]);

        // And a text put back is the text that was read.
        write(root.path(), "02 — History", "Salt Road", "One.\n\nTwo.\n\nTwo.", "");
        let library = load(root.path());
        settle(&pool, &library).await.unwrap();
        assert!(
            changed_since_read(&pool, &library).await.unwrap().is_empty(),
            "a text put back was called changed"
        );
        let current: i64 = sqlx::query_scalar("SELECT count(*) FROM revisions WHERE current = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(current, 1, "one version of a piece is served at a time");
    }

    #[tokio::test]
    async fn a_renamed_file_is_called_renamed() {
        let (pool, root) = (pool().await, tempfile::tempdir().unwrap());
        write(root.path(), "02 — History", "Salt Road", "The caravan left.", "");
        write(root.path(), "02 — History", "Lighthouse", "The lamp.", "");
        settle(&pool, &load(root.path())).await.unwrap();

        let shelf = root.path().join("02 — History");
        std::fs::rename(shelf.join("Salt Road.md"), shelf.join("The road of salt.md")).unwrap();
        std::fs::remove_file(shelf.join("Lighthouse.md")).unwrap();
        let publication = settle(&pool, &load(root.path())).await.unwrap();
        assert_eq!(
            publication.moved,
            [Moved {
                from: "02-history/salt-road".into(),
                to: "02-history/the-road-of-salt".into()
            }]
        );
        assert_eq!(publication.gone, ["02-history/lighthouse"]);
        assert!(publication.added.is_empty(), "a renamed file was also called new");
        assert_eq!(publication.summary(), "1 renamed, 1 gone");
    }

    #[tokio::test]
    async fn a_stand_emptied_by_mistake_does_not_begin_again() {
        // Publishing the wrong directory empties the shelves. The library put
        // back after it is new to the reader, not the first ever seen.
        let (pool, root) = (pool().await, tempfile::tempdir().unwrap());
        write(root.path(), "02 — History", "Salt Road", "The caravan left.", "");
        let first = settle(&pool, &load(root.path())).await.unwrap();
        assert!(first.first);
        assert_eq!(first.added, [], "every piece of the first library was called new");
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(settle(&pool, &load(empty.path())).await.unwrap().summary(), "1 gone");
        assert_eq!(settle(&pool, &load(root.path())).await.unwrap().summary(), "1 new");
    }

    #[tokio::test]
    async fn a_release_that_reads_the_file_differently_changes_nothing_for_the_reader() {
        // Otherwise the first update to read the markdown better would call
        // every piece the reader ever finished back as rewritten.
        let (pool, root) = (pool().await, tempfile::tempdir().unwrap());
        write(root.path(), "02 — History", "Salt Road", "The caravan left.", "");
        let library = load(root.path());
        settle(&pool, &library).await.unwrap();
        // As a release before this one had recorded it, and as a phone still
        // holds it.
        sqlx::query("UPDATE revisions SET rev = 'old', text = 'old', paragraphs = 'old'")
            .execute(&pool)
            .await
            .unwrap();
        progress::set_read(&pool, "02-history/salt-road", true, None, Some("old")).await.unwrap();

        let publication = settle(&pool, &library).await.unwrap();
        assert_eq!(publication, Publication::default(), "the author changed nothing");
        assert!(
            changed_since_read(&pool, &library).await.unwrap().is_empty(),
            "the reader was called back for nothing"
        );

        let piece = library.piece("02-history/salt-road").unwrap();
        assert_eq!(
            text_of(&pool, piece, Some("old")).await.unwrap(),
            piece.text_digest,
            "a late report brought the old reading back"
        );
    }

    #[tokio::test]
    async fn pieces_read_before_this_was_kept_are_watched_from_now_on() {
        let (pool, root) = (pool().await, tempfile::tempdir().unwrap());
        write(root.path(), "02 — History", "Salt Road", "The caravan left.", "");
        progress::set_read(&pool, "02-history/salt-road", true, None, None).await.unwrap();
        let library = load(root.path());
        settle(&pool, &library).await.unwrap();
        assert!(changed_since_read(&pool, &library).await.unwrap().is_empty());

        write(root.path(), "02 — History", "Salt Road", "The caravan came back.", "");
        let library = load(root.path());
        settle(&pool, &library).await.unwrap();
        assert_eq!(changed_since_read(&pool, &library).await.unwrap()["02-history/salt-road"], [0]);
    }
}
