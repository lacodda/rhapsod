---
title: Publishing content
description: Copy a library onto the stand and make the server pick it up - one script per platform, configured from the environment.
---

The library is written somewhere else - a vault, an editor, wherever writing happens - and **published** to the directory the server reads. Publishing is a copy followed by one API call, and `tools/publish-content.sh` and `tools/publish-content.ps1` are that copy and that call.

## Configuration

Both scripts read the same variables from the environment, and read a `.env` in the repository root if there is one. Values already set in the environment win, so a one-off publish to a different stand is a prefix on the command line rather than an edit.

The file is read as UTF-8. Write it as UTF-8 too: Windows PowerShell 5.1 decodes a file without a byte order mark using the system codepage, so a library whose directory is named in a non-Latin script would otherwise arrive as mojibake and the script would refuse to publish a directory that is plainly there.

| Variable | Required | Default | Purpose |
| --- | --- | --- | --- |
| `RHAPSOD_PUBLISH_SRC` | yes | - | The local library directory to publish. |
| `RHAPSOD_PUBLISH_HOST` | yes | - | The ssh host to publish to, as ssh resolves it. |
| `RHAPSOD_PUBLISH_DEST` | yes | - | The directory on that host to publish into: the host path the stand's `.env` sets as `RHAPSOD_CONTENT` (for example `/srv/rhapsod/content`), which compose mounts into the container. |
| `RHAPSOD_PUBLISH_URL` | no | `http://localhost:8084` | Base URL of the running server, called to reindex after the copy. |
| `RHAPSOD_PASSWORD` | no | - | The reading password of a locked stand, in plain text. Without it a publish works the same and names nothing. |

These are **not** server configuration. The server never reads them; it only ever learns about a publish through `POST /api/reindex`. The variables the server itself reads are on the [Configuration](/rhapsod/reference/configuration/) page.

Two similarly named settings are different things. `RHAPSOD_CONTENT` is in the stand's `.env`: a path on the host, which compose mounts into the container. `RHAPSOD_CONTENT_DIR` is the server's own setting: where it reads the library from inside its process, `/content` in the image. `RHAPSOD_PUBLISH_DEST` names the first of them, because the copy lands on the host.

Publishing works the same whether the stand is open or [locked](/rhapsod/guides/locking-a-stand/): `POST /api/reindex` and `GET /api/health` are in front of the password, because a publishing script on the same network is not a browser and a monitor is not a reader.

`.env.example` carries them, commented out.

## Publishing

On Linux, macOS, or Git Bash:

```sh
export RHAPSOD_PUBLISH_SRC=./library
export RHAPSOD_PUBLISH_HOST=pi
export RHAPSOD_PUBLISH_DEST=/srv/rhapsod/content
export RHAPSOD_PUBLISH_URL=http://pi:8084

./tools/publish-content.sh
```

On Windows, in PowerShell:

```powershell
$env:RHAPSOD_PUBLISH_SRC = './library'
$env:RHAPSOD_PUBLISH_HOST = 'pi'
$env:RHAPSOD_PUBLISH_DEST = '/srv/rhapsod/content'
$env:RHAPSOD_PUBLISH_URL = 'http://pi:8084'

.\tools\publish-content.ps1
```

The PowerShell script is written for Windows PowerShell 5.1, which is what a Windows machine has without installing anything.

Either way the script says what it did and ends with what the server now holds:

```
publish-content: rsync ./library/ -> pi:/srv/rhapsod/content/ (with --delete)
publish-content: reindexing http://pi:8084
publish-content: published with rsync; the server now serves
  184 pieces on 26 shelves
  1 new, 2 changed
  new      02-history/the-long-winter - The Long Winter
  changed  02-history/the-salt-road - The Salt Road (2 of 36 paragraphs)
  changed  19-letters/the-lighthouse-letters - The Lighthouse Letters (not the text)
```

This comes from the server, not from the script, and it is the receipt that the publish landed: what the stand serves now, and how it differs from the publication before. A copy that silently went to the wrong directory shows up here as `nothing changed since the last publication`.

| Line | Meaning |
| --- | --- |
| `new` | A piece the stand did not have. |
| `changed` | A piece that differs, with how many of its paragraphs are new or rewritten. Whoever has read it sees it marked [changed](/rhapsod/concepts/what-the-reader-remembers/#read-and-rewritten-since) - unless the line says `not the text`: a neighbour, the song seed or a declared field. |
| `renamed` | The same text under another file name. **Everything read, kept and noted stays under the old name**, because the name is what it is kept by. Give the file its old name back unless you mean it. |
| `gone` | A piece that left the library. |

On a [locked stand](/rhapsod/guides/locking-a-stand/) the names are only for the reader, and the script without a password gets the second line and no more. Set `RHAPSOD_PASSWORD` and it signs in for the length of the call.

## Publishing the plan of topics

The reader can ask for a novella that has not been written yet, but only if the stand knows what could be. That comes from one file next to the library: **`topics.md`**, in the directory being published.

It is the plan the author already keeps, in the shape they already write it:

```markdown
# The plan

## 01 — Paradoxes and effects

- [ ] The liar paradox
- [ ] Buridan's ass

## 02 — History
```

Two rules, and they follow the way the plan is already used:

- **`- [ ] Title` is a topic; `- [x] Title` is not.** A ticked topic has been written - it left the plan for the library, and offering it as something to request would be offering something that already exists.
- **Sub-headings inside a shelf are flattened.** They organise the author's filing; a reader pointing at a topic does not need to know which drawer it came from.

If the plan already lives inside the directory being published, it travels with everything else and there is nothing more to do.

More often it lives somewhere else entirely - an author's plan is not usually filed with the finished work. Point `RHAPSOD_PUBLISH_TOPICS` at it and the publishing script copies it in as `topics.md`:

```sh
export RHAPSOD_PUBLISH_TOPICS=../plan/topics.md
./tools/publish-content.sh
```

It is copied **after** the library, which matters: rsync publishes with `--delete`, and a plan that arrived first would be removed as a stray file before the reindex ever saw it.

A reindex re-reads the plan along with the library, so adding topics and republishing is enough.

A stand with no `topics.md` simply offers nothing to ask for. That is not an error, and the rest of the reader works exactly as before.

## rsync, or scp

The scripts prefer `rsync -a --delete` and fall back to `scp -r` when rsync is not on the machine - which on Windows it usually is not. The line they print says which one ran, because the two are not equivalent in cost:

- **rsync** sends the difference. Republishing a library after correcting one piece moves one file.
- **scp** sends everything, every time, and cannot delete on its own - so the fallback clears the destination over ssh first and copies the whole library back.

Both end at the same state. If you publish often, installing rsync on the Windows side is worth it.

## What `--delete` implies

`--delete` means the stand becomes a mirror of the source, not an accumulation of everything ever published. A piece you removed from your vault disappears from the shelf.

That is the point. Without it, a piece deleted at the source would stay readable on the stand forever, and the library on the Pi would slowly become a different library from the one you write - with no way to tell which pieces are real except by comparing them by hand.

Two consequences worth knowing before the first run:

- **The destination directory belongs to rhapsod.** Anything in it that is not part of your library gets deleted. Publish into a directory that holds nothing else - `/srv/rhapsod/content`, not a home directory.
- **Pointing `RHAPSOD_PUBLISH_SRC` at the wrong directory empties the stand.** A source with no markdown in it mirrors faithfully: the shelf ends up empty. The reindex counts are how you notice immediately - `{"pieces":0,"sections":0}` after a publish that should have moved nothing.

Nothing about your reading is at risk either way. Progress, notes and highlights live in the database, keyed to the piece, and never in the content directory ([ADR 0002](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0002-content-as-files.md)). Republishing a piece - or removing and restoring it - leaves what you marked in it intact. Getting those marks back out is the other direction, and its own script: [Taking your marks back to the vault](/rhapsod/guides/exporting-marks/).

## When it refuses

Every requirement is checked before anything is copied, because a publish that fails halfway across a network has already changed the stand. A missing variable names itself:

```
publish-content: RHAPSOD_PUBLISH_HOST is not set: name the ssh host to publish to (e.g. pi)
```

and so does a source that is not there:

```
publish-content: RHAPSOD_PUBLISH_SRC is not a directory: ./no-such-library
```

If the copy itself fails - an unreachable host, a refused key - the script stops there and does **not** reindex. Leaving the old index in place is the safer half-state: the stand keeps serving the library it had rather than reindexing a directory that a failed copy left half-written.

## Checking what landed

What the reindex answers is the immediate receipt. `/api/health` is the one you can ask later, from anywhere:

```sh
curl http://pi:8084/api/health
```

```json
{"status":"ok","version":"1.1.0","pieces":2,"indexed_seconds_ago":1450}
```

For everything else the API offers, see the [API reference](/rhapsod/reference/api/).
