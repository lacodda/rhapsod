//! Where the reader is.
//!
//! Three states, one of which needs no storage: a piece with no row has not
//! been opened. What is kept is the paragraph the reader last saw and when
//! they were last there, which is enough to answer both questions the app
//! asks - "where was I" and "what now".

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::library::Library;

/// How far the reader got with one piece.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, sqlx::FromRow)]
pub struct State {
    pub piece_id: String,
    /// `reading` or `read`.
    pub status: String,
    /// Index of the paragraph last seen.
    pub paragraph: i64,
    pub updated_at: String,
    pub read_at: Option<String>,
    /// Which text was read: a digest (see `revisions`), carried by the export
    /// so that a rebuilt stand still sees a piece change after it was read.
    /// Absent while a piece is being read, and from exports taken before it
    /// was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_text: Option<String>,
}

/// What the reader has to show for themselves.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Stats {
    /// Pieces finished.
    pub read: i64,
    /// Words in the pieces finished: the number that grows visibly.
    pub words: i64,
    /// Days in a row with at least one piece finished, counting back from
    /// today; a day missed ends it.
    pub streak: i64,
}

/// One time a piece was opened.
///
/// A row that is written once and never changed: the reading state says where
/// the reader is, this says when they were there.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, sqlx::FromRow)]
pub struct Opening {
    pub piece_id: String,
    pub opened_at: String,
}

/// Marks a piece as being read, without moving a finished one back, and logs
/// the opening.
///
/// Opening a piece that is already read must not undo that: a reader who
/// returns to a favourite has not unfinished it. The return is still an
/// opening, and the journal wants it: "read it in May, came back to it twice
/// since" is the thing a single row per piece cannot say.
///
/// # Errors
///
/// Fails when the database rejects the write.
pub async fn opened(pool: &SqlitePool, piece_id: &str, marked_at: Option<&str>) -> Result<()> {
    sqlx::query(
        "INSERT INTO reading_state (piece_id, status, marked_at) VALUES (?, 'reading', ?)
         ON CONFLICT (piece_id) DO UPDATE
            SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                marked_at  = max(coalesce(marked_at, ''), coalesce(excluded.marked_at, ''))",
    )
    .bind(piece_id)
    .bind(marked_at)
    .execute(pool)
    .await
    .context("failed to record that the piece was opened")?;

    // The device's clock when the report carries one: an opening queued on a
    // train is delivered hours later, and the journal should say when the
    // piece was read, not when the stand heard. A second delivery of the same
    // report lands on the same key and is ignored.
    sqlx::query(
        "INSERT OR IGNORE INTO openings (piece_id, opened_at)
         VALUES (?, coalesce(?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')))",
    )
    .bind(piece_id)
    .bind(marked_at)
    .execute(pool)
    .await
    .context("failed to log the opening")?;
    Ok(())
}

/// Records the paragraph the reader is looking at.
///
/// The position only ever moves forward for a piece being read: a phone that
/// syncs a stale position after the desktop has moved on would otherwise send
/// the reader backwards. Re-reading from the top is done by finishing and
/// reopening, not by scrolling up.
///
/// # Errors
///
/// Fails when the database rejects the write.
pub async fn at_paragraph(pool: &SqlitePool, piece_id: &str, paragraph: i64, marked_at: Option<&str>) -> Result<()> {
    let paragraph = paragraph.max(0);
    sqlx::query(
        "INSERT INTO reading_state (piece_id, status, paragraph, marked_at) VALUES (?, 'reading', ?, ?)
         ON CONFLICT (piece_id) DO UPDATE
            SET paragraph  = max(paragraph, excluded.paragraph),
                updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                marked_at  = max(coalesce(marked_at, ''), coalesce(excluded.marked_at, ''))",
    )
    .bind(piece_id)
    .bind(paragraph)
    .bind(marked_at)
    .execute(pool)
    .await
    .context("failed to record the reading position")?;
    Ok(())
}

/// Marks a piece finished, or puts a finished one back to being read.
///
/// Unlike the position, this does not only move one way, so a late delivery
/// cannot be resolved by taking the larger value: a piece marked unread on a
/// train and delivered at home would lose to the "read" it was undoing. The
/// device's own clock decides instead, and a change older than what is stored
/// is dropped (ADR 0003).
///
/// `text` is the digest of the text that was read. A piece marked read a
/// second time, after it changed, takes the new one: the reader has said they
/// have seen it as it is now.
///
/// # Errors
///
/// Fails when the database rejects the write.
pub async fn set_read(pool: &SqlitePool, piece_id: &str, read: bool, marked_at: Option<&str>, text: Option<&str>) -> Result<()> {
    // The `WHERE` on the upsert is what drops a stale change, and it reads the
    // same in both statements: an empty string stands in for "no time known",
    // which sorts before every real stamp - correct for the rows written
    // before the queue existed.
    if read {
        // The day a piece was finished is the device's day when the report
        // carries one: a piece finished on a train on Friday night and
        // delivered on Saturday morning was read on Friday, and the streak
        // and the journal should say so.
        sqlx::query(
            "INSERT INTO reading_state (piece_id, status, read_at, marked_at, read_text)
             VALUES (?, 'read', coalesce(?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')), ?, ?)
             ON CONFLICT (piece_id) DO UPDATE
                SET status     = 'read',
                    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                    marked_at  = excluded.marked_at,
                    -- The day a piece was finished is set once. Re-reading it
                    -- does not move the day it was first read, which is what
                    -- a streak counts.
                    read_at    = coalesce(read_at, excluded.read_at),
                    read_text  = coalesce(excluded.read_text, read_text)
              WHERE coalesce(excluded.marked_at, '') >= coalesce(reading_state.marked_at, '')",
        )
        .bind(piece_id)
        .bind(marked_at)
        .bind(marked_at)
        .bind(text)
        .execute(pool)
        .await
        .context("failed to mark the piece read")?;
    } else {
        sqlx::query(
            "INSERT INTO reading_state (piece_id, status, marked_at) VALUES (?, 'reading', ?)
             ON CONFLICT (piece_id) DO UPDATE
                SET status     = 'reading',
                    read_at    = NULL,
                    read_text  = NULL,
                    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                    marked_at  = excluded.marked_at
              WHERE coalesce(excluded.marked_at, '') >= coalesce(reading_state.marked_at, '')",
        )
        .bind(piece_id)
        .bind(marked_at)
        .execute(pool)
        .await
        .context("failed to mark the piece unread")?;
    }
    Ok(())
}

/// Every piece the reader has touched.
///
/// The whole set in one query: it is at most a few thousand small rows, and
/// the app needs all of them at once to render counters and to decide what to
/// offer next while offline.
///
/// # Errors
///
/// Fails when the database cannot be read.
pub async fn all(pool: &SqlitePool, since: Option<&str>) -> Result<Vec<State>> {
    // `since` of `None` is every row: the same query serves a full export and
    // an incremental one, so there is no second code path to keep in step.
    sqlx::query_as::<_, State>(
        "SELECT piece_id, status, paragraph, updated_at, read_at, read_text
           FROM reading_state
          WHERE updated_at > coalesce(?, '')
          ORDER BY updated_at, piece_id",
    )
    .bind(since)
    .fetch_all(pool)
    .await
    .context("failed to read the reading state")
}

/// Every opening on record, oldest first.
///
/// Openings are never edited, so the moment itself is the change stamp and
/// `since` cuts on it directly.
///
/// # Errors
///
/// Fails when the database cannot be read.
pub async fn openings(pool: &SqlitePool, since: Option<&str>) -> Result<Vec<Opening>> {
    sqlx::query_as::<_, Opening>(
        "SELECT piece_id, opened_at
           FROM openings
          WHERE opened_at > coalesce(?, '')
          ORDER BY opened_at, piece_id",
    )
    .bind(since)
    .fetch_all(pool)
    .await
    .context("failed to read the openings")
}

/// The piece to continue: the most recently touched one still unfinished.
///
/// # Errors
///
/// Fails when the database cannot be read.
pub async fn continue_with(pool: &SqlitePool) -> Result<Option<State>> {
    sqlx::query_as::<_, State>(
        "SELECT piece_id, status, paragraph, updated_at, read_at, read_text
           FROM reading_state
          WHERE status = 'reading'
          ORDER BY updated_at DESC
          LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .context("failed to find where to continue")
}

/// What the reader has read.
///
/// # Errors
///
/// Fails when the database cannot be read.
pub async fn stats(pool: &SqlitePool, library: &Library) -> Result<Stats> {
    let finished: Vec<(String, Option<String>)> = sqlx::query_as("SELECT piece_id, read_at FROM reading_state WHERE status = 'read'")
        .fetch_all(pool)
        .await
        .context("failed to read the statistics")?;

    // Words come from the library rather than from a column: the file is the
    // truth about its own length, and a piece that was rewritten should count
    // as what it is now.
    let words = finished
        .iter()
        .filter_map(|(id, _)| library.piece(id))
        .map(|piece| i64::try_from(piece.words).unwrap_or(i64::MAX))
        .sum();

    let mut days: Vec<&str> = finished
        .iter()
        .filter_map(|(_, read_at)| read_at.as_deref())
        .map(|stamp| &stamp[..10.min(stamp.len())])
        .collect();
    days.sort_unstable();
    days.dedup();

    let today = sqlx::query_scalar::<_, String>("SELECT strftime('%Y-%m-%d', 'now')")
        .fetch_one(pool)
        .await
        .context("failed to read the current date")?;
    let yesterday = sqlx::query_scalar::<_, String>("SELECT strftime('%Y-%m-%d', 'now', '-1 day')")
        .fetch_one(pool)
        .await
        .context("failed to read yesterday's date")?;

    Ok(Stats {
        read: i64::try_from(finished.len()).unwrap_or(i64::MAX),
        words,
        streak: streak(&days, &today, &yesterday),
    })
}

/// Consecutive days ending today or yesterday.
///
/// Yesterday counts as the end of a live streak: a reader who has not read
/// yet today has not broken anything, and telling them they have at breakfast
/// is both wrong and discouraging.
fn streak(days_sorted: &[&str], today: &str, yesterday: &str) -> i64 {
    let Some(&last) = days_sorted.last() else {
        return 0;
    };
    if last != today && last != yesterday {
        return 0;
    }

    let mut streak = 1;
    for pair in days_sorted.windows(2).rev() {
        if next_day(pair[0]).as_deref() == Some(pair[1]) {
            streak += 1;
        } else {
            break;
        }
    }
    streak
}

/// The day after a `YYYY-MM-DD` date, by the calendar.
///
/// Written out rather than pulled from a date crate: this is the only date
/// arithmetic in the product, and a dependency for it would be heavier than
/// the twelve lines it replaces.
fn next_day(date: &str) -> Option<String> {
    let mut parts = date.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;

    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let length = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };

    Some(if day < length {
        format!("{year:04}-{month:02}-{:02}", day + 1)
    } else if month < 12 {
        format!("{year:04}-{:02}-01", month + 1)
    } else {
        format!("{:04}-01-01", year + 1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn an_untouched_piece_has_no_state() {
        // The third status is the absence of a row; nothing has to keep it in
        // sync with the other two.
        let pool = pool().await;
        let left = all(&pool, None).await.unwrap();
        assert!(left.is_empty(), "expected nothing, got {left:?}");
        assert!(continue_with(&pool).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn opening_a_piece_starts_it() {
        let pool = pool().await;
        opened(&pool, "02-istoriya/god-bez-leta", None).await.unwrap();

        let states = all(&pool, None).await.unwrap();
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].status, "reading");
        assert_eq!(states[0].paragraph, 0);
    }

    #[tokio::test]
    async fn reopening_a_finished_piece_does_not_unfinish_it() {
        // A reader who returns to a favourite has not undone having read it.
        let pool = pool().await;
        set_read(&pool, "a/b", true, None, None).await.unwrap();
        opened(&pool, "a/b", None).await.unwrap();
        assert_eq!(all(&pool, None).await.unwrap()[0].status, "read");
    }

    #[tokio::test]
    async fn a_piece_is_finished_on_the_day_the_device_says() {
        // Finished on a train on Friday night, delivered on Saturday morning:
        // the streak and the journal both want Friday.
        let pool = pool().await;
        set_read(&pool, "a/b", true, Some("2026-05-01T23:40:00.000Z"), None).await.unwrap();
        assert_eq!(all(&pool, None).await.unwrap()[0].read_at.as_deref(), Some("2026-05-01T23:40:00.000Z"));

        // Finishing it again later does not move the day it was first read.
        set_read(&pool, "a/b", true, Some("2026-06-01T10:00:00.000Z"), None).await.unwrap();
        assert_eq!(all(&pool, None).await.unwrap()[0].read_at.as_deref(), Some("2026-05-01T23:40:00.000Z"));
    }

    #[tokio::test]
    async fn every_opening_is_logged_even_of_a_finished_piece() {
        // The reading state has one row per piece; the log is what says the
        // reader came back. A return to a read piece is still an opening.
        let pool = pool().await;
        opened(&pool, "a/b", Some("2026-05-01T10:00:00.000Z")).await.unwrap();
        set_read(&pool, "a/b", true, Some("2026-05-01T10:30:00.000Z"), None).await.unwrap();
        opened(&pool, "a/b", Some("2026-06-01T10:00:00.000Z")).await.unwrap();

        let log = openings(&pool, None).await.unwrap();
        assert_eq!(log.len(), 2, "a return to a finished piece was not logged");
        assert_eq!(log[0].opened_at, "2026-05-01T10:00:00.000Z", "the log did not keep the device's clock");
        assert_eq!(log[1].opened_at, "2026-06-01T10:00:00.000Z");
        assert_eq!(all(&pool, None).await.unwrap()[0].status, "read", "the return unfinished the piece");
    }

    #[tokio::test]
    async fn an_opening_delivered_twice_is_logged_once() {
        // A queue drained twice after a dropped connection sends the same
        // report again; the log must not turn one opening into two.
        let pool = pool().await;
        opened(&pool, "a/b", Some("2026-05-01T10:00:00.000Z")).await.unwrap();
        opened(&pool, "a/b", Some("2026-05-01T10:00:00.000Z")).await.unwrap();
        assert_eq!(openings(&pool, None).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_opening_without_a_device_clock_takes_the_stands() {
        let pool = pool().await;
        opened(&pool, "a/b", None).await.unwrap();
        let log = openings(&pool, None).await.unwrap();
        assert_eq!(log.len(), 1);
        assert!(log[0].opened_at.ends_with('Z') && log[0].opened_at.len() >= 20, "{:?}", log[0].opened_at);
    }

    #[tokio::test]
    async fn openings_since_a_moment_leave_out_the_older_ones() {
        let pool = pool().await;
        opened(&pool, "a/b", Some("2026-05-01T10:00:00.000Z")).await.unwrap();
        opened(&pool, "a/c", Some("2026-06-01T10:00:00.000Z")).await.unwrap();
        let recent = openings(&pool, Some("2026-05-15T00:00:00.000Z")).await.unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].piece_id, "a/c");
    }

    #[tokio::test]
    async fn the_position_does_not_go_backwards() {
        // A phone that syncs a stale position after the desktop moved on
        // would otherwise send the reader back up the page.
        let pool = pool().await;
        at_paragraph(&pool, "a/b", 12, None).await.unwrap();
        at_paragraph(&pool, "a/b", 3, None).await.unwrap();
        assert_eq!(all(&pool, None).await.unwrap()[0].paragraph, 12);

        at_paragraph(&pool, "a/b", 20, None).await.unwrap();
        assert_eq!(all(&pool, None).await.unwrap()[0].paragraph, 20);
    }

    #[tokio::test]
    async fn a_negative_position_is_the_top() {
        let pool = pool().await;
        at_paragraph(&pool, "a/b", -5, None).await.unwrap();
        assert_eq!(all(&pool, None).await.unwrap()[0].paragraph, 0);
    }

    #[tokio::test]
    async fn an_incremental_export_leaves_out_what_has_not_changed() {
        // The same row across the boundary: aged, then moved again through
        // the module's own function, which stamps "now". An incremental
        // export has to see the new paragraph, not skip the row because it
        // already knew about it.
        let pool = pool().await;
        at_paragraph(&pool, "a/b", 3, None).await.unwrap();
        sqlx::query("UPDATE reading_state SET updated_at = '2020-01-01T00:00:00.000Z' WHERE piece_id = 'a/b'")
            .execute(&pool)
            .await
            .unwrap();

        assert!(
            all(&pool, Some("2025-01-01T00:00:00.000Z")).await.unwrap().is_empty(),
            "an aged row was reported as changed"
        );

        at_paragraph(&pool, "a/b", 9, None).await.unwrap();

        let changed = all(&pool, Some("2025-01-01T00:00:00.000Z")).await.unwrap();
        assert_eq!(changed.len(), 1, "a piece moved after the bound did not reach an incremental export");
        assert_eq!(changed[0].piece_id, "a/b");
        assert_eq!(changed[0].paragraph, 9, "the incremental export did not carry the new paragraph");

        assert!(
            all(&pool, Some("2999-01-01T00:00:00.000Z")).await.unwrap().is_empty(),
            "a bound after the change still returned the row"
        );
    }

    #[tokio::test]
    async fn finishing_and_unfinishing_are_both_possible() {
        let pool = pool().await;
        set_read(&pool, "a/b", true, None, None).await.unwrap();
        let state = &all(&pool, None).await.unwrap()[0];
        assert_eq!(state.status, "read");
        assert!(state.read_at.is_some());

        set_read(&pool, "a/b", false, None, None).await.unwrap();
        let state = &all(&pool, None).await.unwrap()[0];
        assert_eq!(state.status, "reading");
        assert!(state.read_at.is_none(), "an unfinished piece still carried a finishing date");
    }

    #[tokio::test]
    async fn re_reading_does_not_move_the_day_it_was_finished() {
        // The streak counts the day a piece was first read; re-reading an old
        // piece must not silently repair a broken streak.
        let pool = pool().await;
        set_read(&pool, "a/b", true, None, None).await.unwrap();
        sqlx::query("UPDATE reading_state SET read_at = '2026-01-01T10:00:00.000Z' WHERE piece_id = 'a/b'")
            .execute(&pool)
            .await
            .unwrap();
        set_read(&pool, "a/b", true, None, None).await.unwrap();
        assert_eq!(all(&pool, None).await.unwrap()[0].read_at.as_deref(), Some("2026-01-01T10:00:00.000Z"));
    }

    #[tokio::test]
    async fn continue_offers_the_last_unfinished_piece() {
        let pool = pool().await;
        opened(&pool, "a/first", None).await.unwrap();
        // A finished piece is not something to continue.
        set_read(&pool, "a/second", true, None, None).await.unwrap();
        sqlx::query("UPDATE reading_state SET updated_at = '2030-01-01T00:00:00.000Z' WHERE piece_id = 'a/second'")
            .execute(&pool)
            .await
            .unwrap();

        let next = continue_with(&pool).await.unwrap().expect("there is an unfinished piece");
        assert_eq!(next.piece_id, "a/first");
    }

    #[tokio::test]
    async fn a_change_from_an_offline_queue_does_not_undo_a_newer_one() {
        // The case the queue exists for: a piece is marked unread on a train,
        // and the phone delivers it after the desktop has marked it read. The
        // device clock decides, not the order the two reached the database.
        let pool = pool().await;
        set_read(&pool, "a/b", true, Some("2026-09-02T12:00:00.000Z"), None).await.unwrap();
        set_read(&pool, "a/b", false, Some("2026-09-02T09:00:00.000Z"), None).await.unwrap();

        let state = &all(&pool, None).await.unwrap()[0];
        assert_eq!(state.status, "read", "a change made earlier undid a later one");
        assert!(state.read_at.is_some(), "the piece lost the day it was finished");
    }

    #[tokio::test]
    async fn a_newer_change_from_the_queue_still_lands() {
        // The other direction of the same rule: late delivery is not stale
        // delivery, and a queue that could never write would be worse than no
        // queue at all.
        let pool = pool().await;
        set_read(&pool, "a/b", true, Some("2026-09-02T09:00:00.000Z"), None).await.unwrap();
        set_read(&pool, "a/b", false, Some("2026-09-02T12:00:00.000Z"), None).await.unwrap();

        let state = &all(&pool, None).await.unwrap()[0];
        assert_eq!(state.status, "reading", "a newer change was dropped as stale");
        assert!(state.read_at.is_none());
    }

    #[tokio::test]
    async fn a_change_with_no_time_does_not_overwrite_one_that_has_it() {
        // Rows written before the queue existed carry no time, and a live
        // report carries none either. Neither may beat a stamped change.
        let pool = pool().await;
        set_read(&pool, "a/b", true, Some("2026-09-02T12:00:00.000Z"), None).await.unwrap();
        set_read(&pool, "a/b", false, None, None).await.unwrap();
        assert_eq!(all(&pool, None).await.unwrap()[0].status, "read");
    }

    #[tokio::test]
    async fn the_same_report_delivered_twice_lands_once() {
        // A connection dropped mid-drain leaves the app unsure whether the
        // write landed, so it retries; the retry must change nothing.
        let pool = pool().await;
        let at = Some("2026-09-02T12:00:00.000Z");
        set_read(&pool, "a/b", true, at, None).await.unwrap();
        let first = all(&pool, None).await.unwrap()[0].clone();
        set_read(&pool, "a/b", true, at, None).await.unwrap();

        let again = all(&pool, None).await.unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].read_at, first.read_at, "a redelivery moved the day it was finished");
    }

    #[test]
    fn a_streak_is_consecutive_days_ending_now() {
        // Yesterday still counts: a reader who has not read yet today has not
        // broken anything, and saying so at breakfast is both wrong and
        // discouraging.
        assert_eq!(streak(&["2026-09-01", "2026-09-02"], "2026-09-02", "2026-09-01"), 2);
        assert_eq!(streak(&["2026-08-31", "2026-09-01"], "2026-09-02", "2026-09-01"), 2);
        // A gap ends it, and only the run at the end counts.
        assert_eq!(streak(&["2026-08-20", "2026-09-01", "2026-09-02"], "2026-09-02", "2026-09-01"), 2);
        // Nothing recent is no streak at all.
        assert_eq!(streak(&["2026-08-01"], "2026-09-02", "2026-09-01"), 0);
        assert_eq!(streak(&[], "2026-09-02", "2026-09-01"), 0);
    }

    #[test]
    fn a_streak_crosses_months_and_years() {
        assert_eq!(streak(&["2026-01-31", "2026-02-01"], "2026-02-01", "2026-01-31"), 2);
        assert_eq!(streak(&["2026-12-31", "2027-01-01"], "2027-01-01", "2026-12-31"), 2);
        // 2028 is a leap year: the 29th exists and follows the 28th.
        assert_eq!(streak(&["2028-02-28", "2028-02-29"], "2028-02-29", "2028-02-28"), 2);
        // 2026 is not: March follows the 28th directly.
        assert_eq!(streak(&["2026-02-28", "2026-03-01"], "2026-03-01", "2026-02-28"), 2);
    }
}
