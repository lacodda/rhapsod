# 0008 · A text is recognised by its digest

Date: 2026-12-31. Status: accepted.

## Context

The library is files, and publishing copies every one of them afresh (ADR 0002). That leaves no trace of what a publication changed: the dates on the stand are the dates of the copy, and the index in memory is replaced whole. Three things wanted to know:

- **The reader.** A piece finished in May and rewritten in June stood on its shelf as read and said nothing.
- **The device.** The background fill skipped every piece it held, so a phone carried the text it had first fetched until the piece happened to be opened at home, and read an old version on the train.
- **The author.** A publication answered with two counts. A piece corrected in place moves neither of them, so "published" and "nothing arrived" looked the same.

A date could not answer any of the three. `written` in the frontmatter is when a piece was written, not when it was last touched, and asking the author to keep a second date by hand is asking for a field that is wrong whenever it matters.

## Decision

- **A piece carries `rev`**, a digest of itself as the API sends it. It is in the index and in the piece. A device compares the two and fetches what differs, and sends `rev` back with "read".
- **Apart from it, the text a reader reads has a digest of its own**: the title, the prose, the line to remember and the reference, as they look on the screen. A library that grows adds neighbours to pieces long since read; each of them has to be fetched again, and none of them has changed for the reader. Bold set on a word and a line broken elsewhere in the file are not changes of the text either.
- **The stand keeps the digests of every version it has served**, paragraph by paragraph, in the table `revisions`. Digests and never the text: the library stays files. A version is kept after it is replaced, because a phone may report on Sunday that it read the one from before Friday's publication, and what differs between the two can be said only while both are known.
- **Beside each version stands the digest of its file.** A release that reads the markdown better makes another text of the same file. The devices fetch it again; the reader is not told of a change, because the author made none, and what was read is carried over to the new digest. Without this the first such release would call every finished piece back.
- **What was read is the version the device had on its screen**, not the one the stand holds when the report arrives. A report without `rev`, from an older app, is taken to mean the text being served.
- **The mark goes when the reader says so**, by marking the piece read again. Opening it is not having read it - the same reason finishing is a button.
- **What a publication changed is worked out against the database**, not against the index in memory, so it survives a restart between two publications - which is what an update of the stand is.
- **The digest is FNV-1a, 64 bits, written out in the source.** The standard library's hasher may change its answers with any release, and these are kept for years. It tells apart versions of one piece by one author; it defends against nobody, and nothing here asks it to.

## Consequences

- **A change is seen from the first start of 1.1.** Pieces read before then are taken to have been read as they stand at that moment. What changed earlier is not known, and is not guessed at.
- **A renamed file is a different piece**, as it has been since the first migration. The publication now says so - `renamed`, with both ids - because the reader's side stays under the old one and only the author can decide what to do about it.
- **Some 400 bytes a version**, kept for good: a library of three hundred pieces, each corrected five times, is about 700 KB in a file that is copied once a day.
- **`rev` is opaque.** It changes when the text does, and also when a release sends something else from the same file. A client compares it for equality and reads nothing into it.
- **The names in the answer to `POST /api/reindex` are for the reader only.** The endpoint is open so that publishing needs no password, and on a locked stand a title is as much behind the door as the text.
