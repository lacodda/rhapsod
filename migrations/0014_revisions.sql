-- Which text was read, and which text the stand serves.
--
-- A piece finished in May and rewritten in June stood on the shelf as read
-- and said nothing. The day it was finished cannot answer that: files carry
-- no trustworthy date - publishing copies them all afresh - so the text itself
-- has to be recognised. Digests, never the text: the library is files and
-- stays files (ADR 0002, ADR 0008).

-- Every version of a piece the stand has served, by the digest of what it
-- sent. Kept after it is replaced: a phone can report on Sunday that it read
-- the version from before Friday's publication, and what differs between the
-- two is only known while both are.
CREATE TABLE revisions (
    piece_id   TEXT NOT NULL,
    -- The whole piece as the API sends it: what a device holding a copy
    -- compares.
    rev        TEXT NOT NULL,
    -- The part of it a reader reads. A piece whose neighbours grew has a new
    -- `rev` and the same `text`.
    text       TEXT NOT NULL,
    -- The digest of each paragraph, in order, separated by spaces.
    paragraphs TEXT NOT NULL,
    -- The file itself. A release that reads the format differently makes
    -- another text of the same file, and that is not the author's change.
    source     TEXT NOT NULL,
    -- 1 for the version being served; a piece that left the library has none.
    current    INTEGER NOT NULL DEFAULT 1 CHECK (current IN (0, 1)),
    seen_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (piece_id, rev)
) STRICT;

-- The `text` of the version the reader finished; null while a piece is being
-- read. For the pieces finished before this column it is filled with what the
-- stand serves when it next starts: from then on a change is seen, and what
-- changed before is not guessed at.
ALTER TABLE reading_state ADD COLUMN read_text TEXT;
