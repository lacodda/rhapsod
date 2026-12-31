---
title: The library
description: What rhapsod serves - section directories of markdown with frontmatter, published from where it is written, and never edited by the reader.
---

The library is a directory of directories. Each one is a **section** - a shelf - and the markdown files in it are the **pieces** on that shelf.

```
library/
├── 02 — History/
│   └── The Salt Road.md
└── 19 — Letters/
    ├── The Lighthouse Letters.md
    └── The Clockmaker's Bet.md
```

## Section directories

A section directory is named `NN — Title`, with an em dash: the number orders the shelves, the title is what a reader sees.

```
19 — Letters
```

A directory that does not follow that shape is still a section - it is named after itself and sorts after every numbered one. A section directory holding no readable pieces is not a shelf at all and never appears: empty directories exist in a vault the moment a section is created, and a shelf with nothing on it is noise in the app.

A directory whose name starts with `_` is never a section. It is how files that belong with the library without being on a shelf travel with it - the reader's digest and quote book that [a merge](/rhapsod/guides/exporting-marks/#where-the-files-go) writes, for one - and it is skipped whatever is inside it, so nothing there depends on having the right frontmatter.

## A piece

A piece is a markdown file with a flat YAML frontmatter block, then prose, then up to four named trailing blocks.

```markdown
---
type: novella
section: 19 — Letters
topic: The Lighthouse Letters
written: 2026-09-01
words: 1012
source: ""
songs: []
---

# The Lighthouse Letters

A rock off the coast, 1888.

---

She writes to him from the mainland, once a month, whatever the sea allows.

## Neighbours

- The Clockmaker's Bet — another kind of waiting.
- [[02 — History/The Salt Road]] — distance measured in a different unit.

## In one line

**"The lamp was for ships. She lit it for him."**

## Song seed

- **Situation:** she keeps the light going past the point of duty.
- **Image:** the harbour master's lamp, still burning at dawn.
```

### Frontmatter

| Field | Meaning |
| --- | --- |
| `type` | What kind of piece this is - a novella, a note, whatever the author's vault distinguishes. |
| `section` | The section directory this piece belongs to, as written. The shelf itself comes from the directory, so this is the vault's own record rather than something the server routes on. |
| `topic` | What the piece is about. This becomes its **title**; without it the first `# ` heading is used, and failing that the filename. |
| `written` | When it was written, carried through as written. |
| `words` | Its length, so the reader can say how long a piece is before opening it. Counted from the body when absent. |
| `source` | Where the material came from, if anywhere. |
| `songs` | Songs the piece has already produced. |

The frontmatter is YAML in name only: flat `key: value` pairs, which is all the format uses. Empty values and `[]` are treated as absent - `source: ""` says the same thing as no `source` line at all.

### The body

Everything before the first named heading is prose, split into paragraphs. Two things are dropped on the way:

- **The title heading.** A leading `# ` is already the piece's title; showing it again would be an empty line of display in every piece.
- **Horizontal rules.** The format separates the moves of a piece with `---`. Those are punctuation for the eye in a markdown file, not paragraphs, and a reader should never see one as a line of text.

Paragraphs stay a list rather than becoming one blob of markdown, because reading position is an index into that list.

Inside a paragraph the format uses three things - `**strong**`, `*emphasis*` and wiki links, `[[path|caption]]` or `[[path]]` - and the server reads them, not the app: a paragraph goes out as [runs of text](/rhapsod/reference/api/#runs-of-text), what a reader sees. One reading of the format means a line kept across a bold word is found again, and a misspelling selected across one is found in the file. A marker that is not closed stays as typed. Why the server and not the app: [ADR 0006](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0006-inline-markup-is-read-on-the-server.md).

### The four trailing blocks

Four headings are known by name and lifted out of the prose, so the reading app can set them apart from the text. Each is `## ` followed by one of the names below, in English or in Russian, in any case - `## In One Line` is the same block as `## In one line`. The English names are the ones the app shows above each block.

| Heading | Becomes | What it is |
| --- | --- | --- |
| `## Neighbours`, `## Neighbors`, `## Соседи` | `neighbours` | Related pieces, as free text. It may name a piece that does not exist yet, and link to one that does. |
| `## In one line`, `## Одной строкой` | `one_liner` | The line meant to be remembered - what a repetition card shows. The bold markers and the quotation marks around it are dropped, and it ends in a full stop unless it ends in a question or an exclamation: `**"The lamp was for ships."**` and `**«The lamp was for ships».**` both become `The lamp was for ships.` |
| `## Song seed`, `## Для песни` | `song` | The song seed: the author's own workbench, kept whole and shown apart from the read. |
| `## Reference`, `## Справка` | `reference` | The reference block: what the piece is about, stated plainly - what the thing is, its field, its dating, whether it is documented or a legend, where it is now. Shown in a frame of its own, because it deliberately drops the voice of the story. |

Any other heading stays in the prose. A piece that invents its own section should keep it rather than lose it.

## How ids are formed

An id is the section slug and the file slug, joined by a slash:

```
19 — Letters/The Clockmaker's Bet.md
        ↓
19-letters/the-clockmaker-s-bet
```

For a section written in Cyrillic, the same rule transliterates rather than percent-encodes. These ids end up in the address bar of a phone, and `tikhaya-gavan` is a link a person can read, while `%D0%A2%D0%B8%D1%85%D0%B0%D1%8F...` is not. Letters and digits pass through lowercased, Cyrillic maps to its latin sound, and everything else becomes a separator - so `Тихая гавань` becomes `tikhaya-gavan`.

The mapping only has to be stable and collision-free within one library, not reversible. Note that `й` and `ы` map to `y`, not to `i`: collapsing them would turn `пары` into `pari`, which reads as a different word.

Renaming a file or its section changes the piece's id, and the reading the database holds against the old id no longer finds it. Renames are cheap in a vault and not free here.

## Where it comes from

The files are published to the directory the server reads - see [Publishing content](/rhapsod/guides/publishing-content/). Publishing is copying; rhapsod has no opinion about the tool that does it, and the scripts in `tools/` are one convenience among many.

## What leads where

A wiki link names a **file**: `[[02 — History/The Salt Road]]` is the file `The Salt Road.md` in the directory `02 — History`, whatever its `topic` says. The server resolves it when it reads the library, so the title of a piece can say more than its file name and the links to it go on working. Whatever stands before the last two segments of the path is your vault's own layout and is ignored.

- **A piece that moved to another shelf** is still found, by the name of its file.
- **A piece that is not written yet** is its caption, not a dead link. The day it is published the caption becomes a link, in every text that names it.
- **What leads to a piece** is shown under its neighbours as **Linked from**: the pieces that name it and that it does not name itself. A piece written in autumn that leans on one from spring is found from the older one too, without going back to add a line to it.

Beside a neighbour stands where you are with it - **read**, **reading**, or nothing for one you have not opened.

## What the server does with it

It reads, and only reads. On startup - and on every `POST /api/reindex` - it walks the directory, parses every file, and holds the result in memory. A personal library is thousands of files at most, and reading them all costs less than keeping a second copy of them consistent in a database.

A file that cannot be read or parsed is skipped with a warning naming it, rather than failing the whole index: one malformed file is a content problem and should not take the library down.

**The server never writes to the content directory** ([ADR 0002](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0002-content-as-files.md)). Everything it remembers about your reading - where you stopped, what you marked, what you wrote in the margin - lives in the database, keyed to the piece id. Re-publishing the library changes what is on the shelf and nothing about your reading of it. The compose file on the stand mounts the directory read-only, so this is enforced and not merely intended.

## What it is not

It is not a wiki and not an editor. The place to change a text is where it was written; the reader shows it, keeps your place, and brings the lines you marked back to you on a schedule.
