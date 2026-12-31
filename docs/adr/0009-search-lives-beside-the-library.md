# 0009 · Search lives beside the library, not in the database

Date: 2026-12-31. Status: accepted.

## Context

A library past a few dozen pieces is one a reader remembers in fragments: "the one with the salt". The plan was `SQLite`'s full-text index, FTS5, with a second column of stems, because FTS5 has no stemmer for Russian and "salt" has to be found in every form it takes.

Three things stood against it once it was looked at closely:

- **The text would move into the database.** The library is files and stays files (ADR 0002), and what the stand remembers of a text is its digest, never the text (ADR 0008). An index in the reader's file would put all of it there, and into every nightly copy of that file.
- **The device needs the same answer.** Half the looking-for happens on a train, over the pieces the phone holds. There is no FTS5 there, so the rule would stand twice whatever the stand used, once in a query language that nobody could run the other side's cases against.
- **A match in the column of stems says nothing about the text.** FTS5 cuts its excerpt from the column that matched, which is a row of stems. Finding the words in the paragraph again, to mark them, would be ours to do either way.

## Decision

- **The index is built in memory with the library**, and replaced with it. It holds the forms of the words and the paragraphs they stand in. The paragraphs that are shown are read again to mark the words.
- **A word is found in all its forms**, by the Snowball stemmers: `rust-stemmers` on the stand and `multilingual-stemmer` on the device. Both were run against the vocabularies Snowball publishes - 49,785 Russian words and 42,650 English - and neither differs from them in one. Two other packages were tried for the device; one stems English by an older algorithm and differs in 2,706 words, the other differs on every `ё`.
- **The script of a word tells its language.** Cyrillic is Russian, Latin is English. There is nothing to configure, and a library may hold both.
- **Everything found holds every word asked for.** Words of one or two letters, and a short list of the commonest longer ones, are left out while another word is there.
- **The last word may be unfinished.** It stands for the words that begin with it, but only when it is found nowhere as it is: otherwise typing a short name would find every longer word it happens to open.
- **The order is one a person can work out**: more of the words in the title first, then pieces where they meet in one paragraph, then pieces that have them in more paragraphs, then reading order. No weights.
- **A place is a paragraph**, not an occurrence. What a reader does with "the next one" on a phone is turn to another paragraph.
- **The reader's own notes and kept lines are searched with the library**, and so is the plan of topics. "Where was that about the salt" is asked by somebody who does not remember whether they read it, wrote it or only wanted it written.
- **The neighbours of a piece are not searched.** They name other pieces, and every piece beside the one looked for would be found with it.
- `tests/shared/search.json` holds the cases both sides are run against.

## Consequences

- **A search costs milliseconds**, and what it costs grows with what is shown rather than with the library: over two thousand pieces, two million words, a word that stands in all of them is answered in about 20 ms by an unoptimised build.
- **Starting takes longer**, since every word is read: a fraction of a second for the library this was written for.
- **Another word of the same root is another word.** "Salty" is not found by "salt" where the stemmer keeps them apart. It is a rule about grammar, not about meaning.
- **A language in another script is found word for word**, without its forms, until its stemmer is added on both sides.
