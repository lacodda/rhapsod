---
title: API
description: Every endpoint the server answers - the library, the session, reading progress, notes and quotes, the export, and the reindex the publishing script calls.
---

The API lives under `/api`. It is JSON in and JSON out.

Whether it asks for anything depends on how the stand was started. With no `RHAPSOD_PASSWORD_HASH` the stand is **open**: everyone who can reach it is the reader, and every endpoint below answers without a session. With a password set the stand is **locked**, and everything about the library and the reading of it is behind [the session](#get-apisession) - see [Locking a stand](/rhapsod/guides/locking-a-stand/).

| Endpoint | On a locked stand |
| --- | --- |
| `GET /api/health` | Open. A monitor has to be able to ask whether the stand is alive. |
| `GET /api/session`, `POST`, `DELETE` | Open. The app has to be able to ask whether it needs a password. |
| `GET /api/library`, `/sections`, `/sections/{section}`, `/pieces/...` | Needs a session. |
| `GET /api/progress`, `POST /api/progress/...`, `GET /api/next` | Needs a session. |
| `GET /api/search` | Needs a session. It answers with the text of the library and the reader's own words. |
| `GET /api/notes`, `POST /api/notes/...`, `/quotes`, `/quotes/{id}` | Needs a session. |
| `GET /api/topics`, `GET /api/requests`, `POST`/`DELETE /api/requests/...`, `POST /api/requests/.../heard` | Needs a session. |
| `GET /api/bookmarks`, `POST`/`DELETE /api/bookmarks/...` | Needs a session. |
| `GET /api/reactions`, `POST`/`DELETE /api/reactions/...` | Needs a session. |
| `GET /api/typos`, `POST /api/typos`, `DELETE /api/typos/{id}` | Needs a session. |
| `GET /api/report` | Needs a session. It names titles and says which ones lost the reader. |
| `GET /api/journal` | Needs a session. It names titles and says which days the reader was in the library. |
| `GET /api/reviews`, `POST /api/reviews/...` | Needs a session. |
| `GET /api/export` | Needs a session. It is the reading state, the notes, the quotes, the schedules, the bookmarks, the requests, the reactions, the typos and the openings at once. |
| `POST /api/reindex` | Open. It is called by a publishing script on the same network, not by a browser. |

A password that protected the reading state and handed out the text would protect nothing that matters, so the library is behind the same gate as the progress.

**Times from the device.** Every write the reader makes can carry the moment it was made, by the clock of the device in their hand ([ADR 0003](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0003-offline-first.md)): `marked_at`, `asked_at`, `felt_at`, `spotted_at`, `created_at`, `at`. A change can sit in the app's queue for days on the road, and it is dated by the road, not by the evening it reached the stand. Each takes one shape, a UTC time like `2026-10-15T13:45:09.184Z` with the fraction optional; anything else - `yesterday`, an offset, a date alone - is refused with `422` before it reaches a table, because the database's date functions answer text they cannot read with nothing, and a review schedule with no next date reads as finished.

**Outside `/api` is the app.** What the build names by its content - everything under `/assets/` - is sent with `Cache-Control: public, max-age=31536000, immutable`: a new build is a new name, so the bytes behind one never change. Everything else - `/`, `index.html`, `sw.js`, the manifest, the icons, and a client route such as `/read/...` - is sent with `no-cache`, so a browser uses its copy only once the stand has confirmed it is still current, and an entry kept past a deploy never names scripts the stand no longer has. A name under `/assets/` that is not there is a `404` rather than the app: it is a file of a build that has been replaced, not a page.

Everything below was captured from a running server over a two-piece library, so the bodies are what you will actually get, down to the field order.

## `GET /api/health`

Liveness and readiness in one place, plus the size of the library being served. Documented in full on its own page: [Health endpoint](/rhapsod/reference/health/).

```sh
curl http://127.0.0.1:8084/api/health
```

```json
{"status":"ok","version":"1.1.0","pieces":2,"indexed_seconds_ago":1450}
```

`pieces` answers the question a deploy actually raises: not "is the server up" but "is it serving the library I just published".

`indexed_seconds_ago` is how long ago the library was last indexed - which is how long ago publishing last reached this stand. A number that keeps growing past a day means a publish did not arrive; the piece count cannot tell you that, because an old library has a count of its own. The full contract is on [the health page](/rhapsod/reference/health/).

## `GET /api/library`

The whole index in one response: every shelf and every piece, without the text.

```sh
curl http://127.0.0.1:8084/api/library
```

```json
{
  "sections": [
    {"id": "02-history", "number": 2, "title": "History", "pieces": 1},
    {"id": "19-letters", "number": 19, "title": "Letters", "pieces": 1}
  ],
  "pieces": [
    {
      "id": "02-history/the-salt-road",
      "section": "02-history",
      "title": "The Salt Road",
      "written": "2026-08-30",
      "words": 953,
      "one_liner": "The caravan never carried what the ledger said.",
      "rev": "59a39b60eb381c13",
      "links": {}
    },
    {
      "id": "19-letters/the-lighthouse-letters",
      "section": "19-letters",
      "title": "The Lighthouse Letters",
      "written": "2026-09-01",
      "words": 1012,
      "one_liner": "The lamp was for ships. She lit it for him.",
      "rev": "7d4a0c70c32a05bd",
      "links": {"02 — History/The Salt Road": "02-history/the-salt-road"}
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `rev` | Which version of the piece the stand serves: a digest of it as this API sends it. Equal means the copy a device holds is current; compare it and read nothing else into it, because a release that sends something new from the same file changes it too. |
| `links` | Where the wiki links in the piece's text lead: the path as written, and the id of the piece it names. A path that names nothing on the shelves is not here, and its caption is the answer. |

A link names a **file**, so the path is matched by the shelf's directory and the file name, not by the title. When the shelf it names does not have the file - the piece moved, or the link gives no shelf - the first piece in reading order with that file name answers, and after it the first with that title. A `#heading` and a trailing `.md` are not part of the name.

One request rather than one per section. The app caches the library for offline reading, and a phone on a home network pays for round trips far more than for bytes.

The pieces come in **reading order**: shelves by their number, pieces within a shelf by their id. That is the order the app walks when it offers what to read next, so a client does not have to reconstruct it.

## `GET /api/sections`

Just the shelves.

```sh
curl http://127.0.0.1:8084/api/sections
```

```json
[
  {"id": "02-history", "number": 2, "title": "History", "pieces": 1},
  {"id": "19-letters", "number": 19, "title": "Letters", "pieces": 1}
]
```

| Field | Meaning |
| --- | --- |
| `id` | Slug of the directory name; the path segment used everywhere else. |
| `number` | The number the directory name starts with. `null` when the directory is not numbered. |
| `title` | The directory name without its number. |
| `pieces` | How many pieces the shelf holds. |

Numbered shelves come first in their numeric order; anything unnumbered follows alphabetically. A section directory with no readable pieces in it is not a shelf and does not appear.

## `GET /api/sections/{section}`

The pieces of one shelf, without their text.

```sh
curl http://127.0.0.1:8084/api/sections/19-letters
```

```json
[
  {
    "id": "19-letters/the-lighthouse-letters",
    "section": "19-letters",
    "title": "The Lighthouse Letters",
    "written": "2026-09-01",
    "words": 1012,
    "one_liner": "The lamp was for ships. She lit it for him.",
    "rev": "7d4a0c70c32a05bd",
    "links": {"02 — History/The Salt Road": "02-history/the-salt-road"}
  }
]
```

A shelf that does not exist is `404`, not an empty list:

```sh
curl -i http://127.0.0.1:8084/api/sections/nope
```

```json
{"error":"no such section"}
```

The distinction matters to a client: an empty array means "this shelf is real and has nothing on it", which is a state a new section genuinely has.

## `GET /api/pieces/{section}/{piece}`

One piece, with everything in it.

```sh
curl http://127.0.0.1:8084/api/pieces/19-letters/the-lighthouse-letters
```

```json
{
  "id": "19-letters/the-lighthouse-letters",
  "section": "19-letters",
  "title": "The Lighthouse Letters",
  "written": "2026-09-01",
  "words": 1012,
  "rev": "7d4a0c70c32a05bd",
  "paragraphs": [
    [{ "text": "A rock off the coast, 1888." }],
    [
      { "text": "She writes to him from the mainland, " },
      { "text": "once a month", "strong": true },
      { "text": ", whatever the sea allows - in " },
      { "text": "the", "em": true },
      { "text": " " },
      { "text": "keeper's hand", "em": true },
      { "text": "." }
    ]
  ],
  "neighbours": [
    [{ "text": "The Clockmaker's Bet", "link": "19 — Letters/The Clockmaker's Bet" }, { "text": " — another kind of waiting." }],
    [{ "text": "The Salt Road", "link": "02 — History/The Salt Road" }, { "text": " — distance measured in a different unit." }]
  ],
  "one_liner": "The lamp was for ships. She lit it for him.",
  "song": [[{ "text": "Situation:", "strong": true }, { "text": " she keeps the light going past the point of duty." }]],
  "reference": [[{ "text": "What this is:", "strong": true }, { "text": " a fictional keeper and a correspondence." }]]
}
```

| Field | Meaning |
| --- | --- |
| `rev` | Which version this is, as in the [index](#get-apilibrary). Sent back with "read", it tells the stand which text that was. |
| `paragraphs` | The prose, one entry per paragraph, each a list of [runs](#runs-of-text). A list rather than one blob of markdown because reading position is an index into it, counted from zero. |
| `neighbours` | Related pieces, as the author wrote them: free text, which may name a piece that does not exist yet. One list of runs per line. |
| `one_liner` | The line meant to be remembered, normalised to end in a full stop. This is what a repetition card shows. `null` when the piece has none. |
| `song` | The song seed - the author's own workbench, kept whole and shown apart from the prose. One list of runs per line. |
| `reference` | The reference block: what the piece is about, stated plainly - area, dating, whether the thing is documented or a legend, where it is now. One list of runs per line; empty for a piece written before the format grew this block. |

### Runs of text

The server reads the light markdown the format uses inside a line and sends what a reader sees: a block is a list of runs, each `{"text": ...}` with `strong`, `em` or `link` when it is bold, emphasised or a wiki link. A flag that is off is left out.

| Written | Sent |
| --- | --- |
| `**once a month**` | `{"text": "once a month", "strong": true}` |
| `*keeper's hand*` | `{"text": "keeper's hand", "em": true}` |
| `[[19 — Letters/The Clockmaker's Bet\|the bet]]` | `{"text": "the bet", "link": "19 — Letters/The Clockmaker's Bet"}` |
| `[[19 — Letters/The Clockmaker's Bet]]` | the same, with the last segment of the path as the text |

A marker that is not closed is text, as is an asterisk that is arithmetic (`2 * 3`) or inside a word. `link` is the path exactly as written; where it leads is in `links` of the piece's entry in the [library index](#get-apilibrary), and a path that is not there leads nowhere yet. Kept apart so that a piece published later turns an old caption into a link without the text being fetched again.

Joining the `text` of a block's runs gives what a reader can select - which is what a [kept line](#post-apiquotes) and a [typo report](#post-apitypos) carry, and what [`GET /api/typos`](#get-apitypos) matches them against.

The id is two path segments rather than one escaped string: it is a shelf and a piece on it, and a URL that shows that is one a person can edit by hand.

A piece that does not exist is `404`:

```json
{"error":"no such piece"}
```

## `POST /api/reindex`

Rebuilds the index from the content directory and answers with what it found.

```sh
curl -X POST http://127.0.0.1:8084/api/reindex
```

```json
{
  "pieces": 3,
  "sections": 2,
  "changes": {"added": 1, "changed": 1, "moved": 0, "gone": 0},
  "details": {
    "added": [{"id": "02-history/the-long-winter", "title": "The Long Winter"}],
    "changed": [{"id": "19-letters/the-lighthouse-letters", "title": "The Lighthouse Letters", "text": true, "paragraphs": 1, "of": 2}],
    "moved": [],
    "gone": []
  }
}
```

| Field | Meaning |
| --- | --- |
| `pieces`, `sections` | What the stand serves now. |
| `changes` | How many pieces differ from the publication before. Absent when that could not be recorded; the library is served all the same. |
| `details` | Which ones. **For the reader only**: a caller without a session on a [locked stand](/rhapsod/guides/locking-a-stand/) gets the counts and no titles. |
| `details.changed[].text` | Whether what a reader reads has changed. `false` when it is only the neighbours, the song seed or a declared field. |
| `details.changed[].paragraphs`, `of` | How many paragraphs are new or rewritten, of how many. `0` with `text` true is a paragraph taken out, or a change in the title, the line to remember or the reference. |
| `details.moved[]` | A file renamed: `from` and `to`, recognised by its text. What was read and noted stays under the old id. |
| `details.gone` | Ids of the pieces that left. |

The comparison is with what the database remembers of the library, so a restart between two publications loses nothing. The first library a database ever sees is not compared with anything.

Asked for `text/plain`, the same answer comes as lines to print, which is how the publishing scripts ask:

```sh
curl -X POST http://127.0.0.1:8084/api/reindex -H 'accept: text/plain'
```

```
3 pieces on 2 shelves
1 new, 1 changed
new      02-history/the-long-winter - The Long Winter
changed  19-letters/the-lighthouse-letters - The Lighthouse Letters (1 of 2 paragraphs)
```

This is what [the publishing scripts](/rhapsod/guides/publishing-content/) call after copying files onto the stand. The server holds the index in memory, so new files on disk are not yet a library: without this call they would wait for a restart.

It is the one endpoint that changes what the server holds, and it changes nothing on disk - the library is read, never written ([ADR 0002](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0002-content-as-files.md)). The counts it returns are the receipt: publish a piece and `pieces` goes up, delete one and it goes down, which is how you tell a real publish from a copy that silently did nothing.

Readers are not interrupted. The index is swapped under a write lock held only for the swap itself, so a request in flight finishes against the index it started with.

## `GET /api/session`

Whether this browser may read, and whether it has to prove anything. The app asks this first: an open stand and a signed-in reader look the same to it, and a locked one gets the sign-in screen.

```sh
curl http://127.0.0.1:8084/api/session
```

On an open stand:

```json
{"open":true,"reader":true}
```

On a locked stand, before signing in:

```json
{"open":false,"reader":false}
```

| Field | Meaning |
| --- | --- |
| `open` | The stand has no password. Everyone who can reach it is the reader. |
| `reader` | This browser may read. Always true on an open stand. |

The two are separate because they answer different questions: `open` is about the stand, `reader` is about the request. A client that only looked at `reader` could not tell a signed-in reader from a stand that never asks.

## `POST /api/session`

Signs in, setting the session cookie.

```sh
curl -i -X POST http://127.0.0.1:8084/api/session \
  -H 'content-type: application/json' \
  -d '{"password":"a good passphrase"}'
```

```
HTTP/1.1 200 OK
set-cookie: rhapsod_session=c7056ef6a7995560bdbbbeb25278c7f3630a1255f295eaa2f764e6e8f8f264fb; Path=/; HttpOnly; SameSite=Lax; Max-Age=7776000
```

```json
{"open":false,"reader":true}
```

The answer has the same shape as `GET`, so a client has one thing to store either way.

The cookie is `HttpOnly` because no script needs to read it, `SameSite=Lax` because the app never posts from another origin, and deliberately **not** `Secure`: the stand is reached over plain HTTP on a home network, and a `Secure` cookie would simply never be stored. `Max-Age` is ninety days, and every request that uses the session pushes it back.

The wrong password is `401`, and nothing is stored:

```sh
curl -X POST http://127.0.0.1:8084/api/session \
  -H 'content-type: application/json' -d '{"password":"not it"}'
```

```json
{"error":"that is not the password"}
```

On an open stand there is nothing to sign in to, and saying so beats handing out a session that protects nothing:

```json
{"error":"this stand has no password"}
```

That one is `400` - the request is not wrong about the password, it is wrong about the stand.

## `DELETE /api/session`

Ends the session.

```sh
curl -i -X DELETE http://127.0.0.1:8084/api/session -b cookies.txt
```

```
HTTP/1.1 200 OK
set-cookie: rhapsod_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0
```

```json
{"open":false,"reader":false}
```

The row is deleted, not merely the cookie forgotten: presenting the same token afterwards gets `{"open":false,"reader":false}` from this endpoint and `401` from anything behind the gate. Sessions are rows rather than signed tokens exactly so that this can be true - a token that cannot be revoked is not a session but a promise.

On an open stand this succeeds and changes nothing, answering `{"open":true,"reader":true}`: there was no session to end.

## `GET /api/sessions`

Every device signed in to this stand, newest first.

```sh
curl http://127.0.0.1:8084/api/sessions -b cookies.txt
```

```json
{
  "devices": [
    {"device":"Android phone","started":"2026-09-12T08:14:22.104Z","seen":"2026-09-19T07:02:55.918Z","current":true},
    {"device":"Windows desktop","started":"2026-08-30T19:41:07.552Z","seen":"2026-09-17T21:15:40.003Z","current":false}
  ]
}
```

| Field | Meaning |
| --- | --- |
| `device` | What the device is, in words: `Android phone`, `iPad`, `Windows desktop`, `a script`. |
| `started` | When it signed in. |
| `seen` | When it was last used. Every request behind the gate pushes this forward. |
| `current` | Whether this is the device asking. |

`current` is the field the list exists for. The others answer "what is signed in"; this one answers "which of these must I not sign out", which is the question a reader has in front of the list.

The label is worked out from the user agent once, when the session starts, and stored with it - not read again on each request, which would rewrite the list under the reader the day their browser updates itself. A session that predates the label, or a browser that says nothing recognisable, is `a device`: honest about what is known rather than a guess the reader would act on.

A session too old to be used is not listed. The rule is the same one the gate refuses it by, so the list never says a device is signed in when its next request would get a `401`.

Behind the reader gate. On an open stand there are no sessions, so the list is empty - no password means nothing to sign in to.

## `DELETE /api/sessions`

Ends every session, **including this one**.

```sh
curl -i -X DELETE http://127.0.0.1:8084/api/sessions -b cookies.txt
```

```
HTTP/1.1 200 OK
set-cookie: rhapsod_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0
```

```json
{"ended":2,"open":false,"reader":false}
```

Including this one is the point, not an oversight. The case this exists for is a phone left on a train or a session opened on somebody else's machine, and "all the others" spares exactly the session that has to die. Every device, this one included, signs in again afterwards.

`ended` is how many sessions were ended, so the reader can see that the number matched the list they were looking at.

## `GET /api/progress`

Everything the reader has read, and what it adds up to. One request: the app needs all of it at once to draw a counter on every shelf and a mark on every row, and to decide what to offer next while offline.

```sh
curl http://127.0.0.1:8084/api/progress
```

```json
{
  "pieces": [
    {
      "piece_id": "02-history/the-salt-road",
      "status": "reading",
      "paragraph": 7,
      "updated_at": "2026-09-02T10:36:35.471Z",
      "read_at": null
    },
    {
      "piece_id": "19-letters/the-lighthouse-letters",
      "status": "read",
      "paragraph": 0,
      "updated_at": "2026-09-02T10:36:35.611Z",
      "read_at": "2026-09-02T10:36:35.611Z",
      "read_text": "14fa9c71d7ba1a2b",
      "changed": [0]
    }
  ],
  "stats": {"read": 1, "words": 1012, "streak": 1},
  "continue_with": "02-history/the-salt-road"
}
```

A reader who has touched nothing gets the same shape with nothing in it:

```json
{"pieces":[],"stats":{"read":0,"words":0,"streak":0},"continue_with":null}
```

| Field | Meaning |
| --- | --- |
| `pieces[].piece_id` | The piece this row is about. **A piece with no row has not been opened** - that is the third status, and it needs no storage. |
| `pieces[].status` | `reading` or `read`. |
| `pieces[].paragraph` | Index into the piece's `paragraphs` array, not a pixel offset. |
| `pieces[].updated_at` | When the row was last touched. This is what orders `continue_with`. |
| `pieces[].read_at` | The day the piece was finished; `null` while it is being read. Set once - re-reading does not move it. |
| `pieces[].read_text` | Which text was read: a digest, there so that an export carries it. Absent while the piece is being read. |
| `pieces[].changed` | For a finished piece whose text is no longer the one that was read: the indexes of the paragraphs that differ. Empty when something changed and there is no paragraph to point at. **Absent when nothing changed**, which is the ordinary case. |
| `stats.read` | Pieces finished. |
| `stats.words` | Words in the pieces finished, counted from the library rather than from a stored column, so a piece that was rewritten counts as what it is now. |
| `stats.streak` | Consecutive days with at least one piece finished, ending today or yesterday. |
| `continue_with` | The most recently touched unfinished piece, or `null`. |

Yesterday counts as the end of a live streak: a reader who has not read yet today has not broken anything, and telling them they have at breakfast is both wrong and discouraging. The rules behind these numbers are in [What the reader remembers](/rhapsod/concepts/what-the-reader-remembers/).

## `POST /api/progress/{section}/{piece}`

Records where the reader is. Answers `204` with no body - the app already knows what it just reported, and a body would be a round trip spent on nothing.

Both kinds of report go through one endpoint because they arrive from the same screen, often in the same second, and splitting them would only make the app choose between two calls.

**A position:**

```sh
curl -X POST http://127.0.0.1:8084/api/progress/02-history/the-salt-road \
  -H 'content-type: application/json' -d '{"paragraph":7}'
```

**Finishing, or putting a finished piece back:**

```sh
curl -X POST http://127.0.0.1:8084/api/progress/19-letters/the-lighthouse-letters \
  -H 'content-type: application/json' -d '{"read":true,"rev":"7d4a0c70c32a05bd"}'
```

**That a piece was opened** - an empty object, which starts a row without claiming a position:

```sh
curl -X POST http://127.0.0.1:8084/api/progress/19-letters/the-lighthouse-letters \
  -H 'content-type: application/json' -d '{}'
```

Every opening is also written to a log of its own, including a return to a piece already read, which is what [the journal](#get-apijournal) is built from. The log takes the device's `marked_at` as the moment when the report carries one, so a piece opened on a train is journalled under the hour it was opened rather than the hour the phone got home; the same report delivered twice lands once.

| Field | Meaning |
| --- | --- |
| `paragraph` | Index of the paragraph last seen. |
| `read` | `true` finishes the piece, `false` puts it back to being read. |
| `rev` | With `read`: which version of the piece was on the screen. |
| `marked_at` | When the device recorded this, as an ISO 8601 timestamp. |

All of them are optional, and the first two may be sent at once.

`rev` is what makes "changed since you read it" true of a piece read on the road. A phone finishes the copy it holds and delivers the report days later, when the stand may serve another text; what was read is the one the phone had. Left out, or naming a version this stand never served, it means the text being served. Finishing a finished piece takes the new `rev`, and with it the `changed` of the piece goes.

`marked_at` is what makes an offline queue safe ([ADR 0003](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0003-offline-first.md)). The app writes changes locally and delivers them when it can reach the stand, so a report can arrive long after it was made - and **a report older than what is stored is dropped**. Without it, a piece marked unread on a train would be undone by the "read" it was undoing, simply because the other device's report happened to arrive first.

A report sent live carries no `marked_at`, which reads as "older than anything the queue can deliver": a live report never overrides a stamped change.

The answer is `204` either way. A rejected-as-stale report is not an error - the app is delivering something it recorded honestly, and the server has something newer - so there is nothing for the app to do about it and nothing to tell the reader.

The position **only moves forward**. A stale report is accepted and changes nothing:

```sh
curl -X POST http://127.0.0.1:8084/api/progress/02-history/the-salt-road \
  -H 'content-type: application/json' -d '{"paragraph":2}'
curl http://127.0.0.1:8084/api/progress
```

```json
{"piece_id":"02-history/the-salt-road","status":"reading","paragraph":7,"updated_at":"2026-09-02T10:36:35.767Z","read_at":null}
```

Still 7; only `updated_at` moved. A phone syncing a position from before the desktop moved on must not send the reader back up the page. Re-reading from the top is done by finishing and reopening, not by scrolling up. A negative index is read as the top.

Opening a finished piece does not unfinish it, and finishing one twice does not move `read_at`. The day a piece was finished is the device's day: `read_at` takes `marked_at` when the report carries one, so a piece finished on a train on Friday night and delivered on Saturday morning was read on Friday, for the streak and for the journal alike.

A report about a piece that is not in the library is refused:

```sh
curl -X POST http://127.0.0.1:8084/api/progress/02-history/nope \
  -H 'content-type: application/json' -d '{"paragraph":1}'
```

```json
{"error":"no such piece"}
```

`404`. It is a stale phone or a typed URL, and storing it would leave rows no screen can ever show.

## `GET /api/next`

What to read next: an unread piece, **preferring another shelf**. The app does not ask this - it applies the same rule to the index and the reading state it holds, so the offer is there on a train - and the endpoint is for everything else that wants to know.

```sh
curl 'http://127.0.0.1:8084/api/next?after=02-history/the-salt-road'
```

```json
{
  "next": {
    "id": "19-letters/the-lighthouse-letters",
    "section": "19-letters",
    "title": "The Lighthouse Letters",
    "written": "2026-09-01",
    "words": 1012,
    "one_liner": "The lamp was for ships. She lit it for him.",
    "rev": "7d4a0c70c32a05bd",
    "links": {"02 — History/The Salt Road": "02-history/the-salt-road"}
  },
  "on_shelf": null
}
```

| Field | Meaning |
| --- | --- |
| `next` | The offer, with the fields `/api/library` gives; `null` when nothing else is unread. |
| `on_shelf` | The next unread piece on the shelf just read, for a reader who wants to stay. `null` when the shelf has none, and without `after`. |

`after` names the piece just finished, so the answer can come from somewhere else. Reading straight down one shelf turns thirty pieces about paradoxes into a textbook, and the format is built for the opposite. The shelves are walked on from the one just read, and round again from the last, so a reader who follows the offer passes through all of them.

If everything unread is on the shelf just finished, that shelf is the answer rather than nothing, and `next` and `on_shelf` are the same piece. The piece named by `after` is never the answer, whether or not it has been marked read: it is the one on the screen.

`after` is optional; without it the first unread piece of the library is the answer. Within the rule, reading order decides, so the answer is the same on every device and does not shuffle underfoot.

## `GET /api/search`

Finds words in the library, in the reader's own notes and kept lines, and in the plan of topics.

```sh
curl -G http://127.0.0.1:8084/api/search --data-urlencode 'q=the salt'
```

```json
{
  "words": ["salt"],
  "pieces": [
    {
      "id": "02-history/the-salt-road",
      "title": [{"text": "The "}, {"text": "Salt", "hit": true}, {"text": " Road"}],
      "places": 4,
      "part": "text",
      "paragraph": 1,
      "excerpt": [{"text": "The guide said that "}, {"text": "salt", "hit": true}, {"text": " does not spoil. What is written about it does."}]
    }
  ],
  "yours": [
    {
      "kind": "quote",
      "id": "0f7c1c1e-5d0b-4a77-9a57-1f0a3f6f7d11",
      "piece": "02-history/the-salt-road",
      "paragraph": 1,
      "excerpt": [{"text": "What is written about it does."}],
      "comment": [{"text": "On archives, and on "}, {"text": "salt", "hit": true}, {"text": "."}],
      "at": "2026-09-05T07:40:00.000Z"
    }
  ],
  "topics": [],
  "found": {"pieces": 1, "yours": 1, "topics": 0},
  "searched": {"pieces": 17, "notes": 1, "quotes": 2}
}
```

| Field | Meaning |
| --- | --- |
| `words` | What was looked for, once the words that say nothing are out: `the` is not here. |
| `pieces` | The pieces that hold every word, fifty at most. `places` counts the paragraphs they stand in, and is zero when only the title has them. `part` is where the excerpt is from: `text`, `one_liner`, `song`, `reference`, or `title` when nothing else has the words - then the excerpt is the line to remember. `paragraph` is the index reading positions use, for `text` alone. |
| `yours` | The reader's notes and kept lines, newest first, fifty at most. `kind` is `note` or `quote`. A note has no `id` and no `paragraph`: there is one for a piece. The piece may have left the library since. |
| `topics` | Topics of the plan that nobody has written yet, as in `/api/topics`. |
| `found` | How many there are of each, shown or not. |
| `searched` | What was looked through, which is what an empty answer is worth. |

Text comes as runs, and `hit` marks the words that were found. An excerpt is cut to about 160 characters, from the beginning of a sentence when one is near.

**A word is found in all its forms**, Russian and English alike: `letter` finds `letters`. Case makes no difference, nor does `ё` for `е` or a stress mark over a vowel. The last word may be unfinished: while it is found nowhere as it stands, it finds the words that begin with it. A space after it says it is finished.

**The order**: more of the words in the title first, then pieces where the words meet in one paragraph, then pieces that have them in more places, then reading order.

Without `q`, or with nothing in it but punctuation, the answer is empty and the status is still `200`.

## `GET /api/notes`

Every note the reader has written, newest first. One request, like the progress: the shelves mark which pieces carry a note, and asking per piece would be a request per row.

```sh
curl http://127.0.0.1:8084/api/notes
```

```json
[
  {
    "piece_id": "19-letters/the-lighthouse-letters",
    "body": "The letters outlived them both. That is the whole story.",
    "updated_at": "2026-09-02T11:22:44.935Z"
  },
  {
    "piece_id": "02-history/the-salt-road",
    "body": "Salt in June, and a whole trade route after it.",
    "updated_at": "2026-09-02T11:22:38.896Z"
  }
]
```

A reader who has written nothing gets `[]`.

| Field | Meaning |
| --- | --- |
| `piece_id` | The piece the note is about. There is at most one note per piece. |
| `body` | Markdown, as typed, trimmed of surrounding whitespace. |
| `updated_at` | When it was last written. This is what orders the list. |

**A piece missing from this list has no note.** An emptied note is deleted rather than kept as an empty row, so the presence of a `piece_id` here is exactly what a note marker on a shelf means.

## `POST /api/notes/{section}/{piece}`

Writes the note on a piece. Answers `204` with no body.

```sh
curl -i -X POST http://127.0.0.1:8084/api/notes/19-letters/the-lighthouse-letters \
  -H 'content-type: application/json' \
  -d '{"body":"The letters outlived them both. That is the whole story."}'
```

```
HTTP/1.1 204 No Content
```

The whole note every time, not a diff. It is a few hundred words at most, and the app saves after a pause in the typing rather than on every keystroke, so this is a request per thought rather than per character.

**`base` says what the edit started from.** The app sends the note as it was when the reader started typing, or `null` when the device did not know the note at all - which is what happens when the app is opened away from home with nothing held. The stand compares it with the note it has, in one step, so two deliveries at once cannot both read the same note:

| `base` | What is stored |
| --- | --- |
| The note the stand has | `body`. The reader was looking at what is here, and this is their edit of it. |
| `null`, or any other text | The note the stand has, a blank line, then `body`. Text the reader never saw is kept, and stays first. |
| Absent | Whichever write is newer by `marked_at`, as below. This is how an app from before `base`, still cached on a phone, is answered. |

```sh
curl -X POST http://127.0.0.1:8084/api/notes/19-letters/the-lighthouse-letters \
  -H 'content-type: application/json' \
  -d '{"body":"Read it again on the train.","marked_at":"2026-09-02T07:40:00.000Z","base":null}'
curl http://127.0.0.1:8084/api/notes
```

```json
[
  {
    "piece_id": "19-letters/the-lighthouse-letters",
    "body": "The letters outlived them both. That is the whole story.\n\nRead it again on the train.",
    "updated_at": "2026-09-02T19:05:12.481Z"
  }
]
```

**A write with a base is decided by what it says, not by the clock.** The note above was typed in the morning and delivered in the evening, after the one written at home; by `marked_at` it is the older of the two, and it is kept anyway - the clock is what lost it before. The stored note carries the newer of the two times. Emptying a note with a base takes away only the text the reader saw, and a write delivered twice, after a connection dropped mid-delivery, changes nothing the second time.

Without a `base`, an optional `marked_at` carries the time the device wrote the note, and works exactly as it does for [progress](#post-apiprogresssectionpiece): a note delivered from an offline queue does not overwrite one written later. **Clearing is a write like any other**, so a note emptied on a train and delivered after the same note was rewritten at home is dropped rather than taking the rewrite with it.

**An empty body deletes the note:**

```sh
curl -X POST http://127.0.0.1:8084/api/notes/19-letters/the-lighthouse-letters \
  -H 'content-type: application/json' -d '{"body":"   "}'
curl http://127.0.0.1:8084/api/notes
```

```json
[]
```

Whitespace counts as empty. There is no separate `DELETE`: clearing the textarea is how a reader deletes a note, and an endpoint they could not reach that way would be one the app never called.

A note on a piece that is not in the library is refused:

```sh
curl -X POST http://127.0.0.1:8084/api/notes/02-history/nope \
  -H 'content-type: application/json' -d '{"body":"x"}'
```

```json
{"error":"no such piece"}
```

`404`. Same rule as progress: it is a stale phone or a typed URL, and storing it would leave a note no screen can ever show.

## `GET /api/quotes`

Every line the reader kept, newest first.

```sh
curl http://127.0.0.1:8084/api/quotes
```

```json
[
  {
    "id": "1f7c2a3e-5b64-4e21-9a0d-6c8f2b91d4a7",
    "piece_id": "19-letters/the-lighthouse-letters",
    "paragraph": 1,
    "text": "She writes to him from the mainland, once a month, whatever the sea allows.",
    "comment": "Twenty years on, and still the same hand.",
    "created_at": "2026-09-02T16:28:08.305Z"
  },
  {
    "id": "9d3b81c0-2f45-4c88-b7e6-31a0d5e79b62",
    "piece_id": "02-history/the-salt-road",
    "paragraph": 1,
    "text": "The caravan never reached the coast that season.",
    "comment": "The drought that started it, 1815.",
    "created_at": "2026-09-02T16:28:08.303Z"
  }
]
```

| Field | Meaning |
| --- | --- |
| `id` | The quote's own id. A quote is not identified by what it says, because the same line can be kept twice. |
| `piece_id` | The piece it came from. |
| `paragraph` | Index of the paragraph it was selected in - the same index the reading position uses. |
| `text` | The exact words the reader selected, trimmed. **This, and not a pair of offsets, is what anchors the highlight.** |
| `comment` | What they wanted to say about it, or `null`. |
| `created_at` | When it was kept. This orders the list, newest first. |

Newest first is the order the quotes page wants; the reading view sorts the quotes of one piece by `paragraph` itself, so they appear down the text in the order they occur in it.

Why the text rather than offsets is in [What the reader remembers](/rhapsod/concepts/what-the-reader-remembers/).

## `POST /api/quotes`

Keeps a line. Answers `201` with the quote as stored.

`client_id` is required, and it **is** the quote's id: it is minted by the device that kept the line, so a highlight made with the stand out of reach can be commented on and removed straight away rather than waiting for an id to come back ([ADR 0003](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0003-offline-first.md)).

`created_at` is optional and carries the device clock, so a line kept on a train is dated by the train rather than by the evening it reached the stand. `text` is the visible text - [runs](#runs-of-text) joined, no markers - which is what the reading view matches it against to pick the line out again, across a bold word or a link if the line crosses one.

```sh
curl -i -X POST http://127.0.0.1:8084/api/quotes   -H 'content-type: application/json'   -d '{"client_id": "1f7c2a3e-5b64-4e21-9a0d-6c8f2b91d4a7", "piece_id": "19-letters/the-lighthouse-letters", "paragraph": 1, "text": "She writes to him from the mainland, once a month, whatever the sea allows.", "comment": "this is the mechanism"}'
```

```
HTTP/1.1 201 Created
content-type: application/json
```

```json
{"id": "1f7c2a3e-5b64-4e21-9a0d-6c8f2b91d4a7", "piece_id": "19-letters/the-lighthouse-letters", "paragraph": 1, "text": "She writes to him from the mainland, once a month, whatever the sea allows.", "comment": "this is the mechanism", "created_at": "2026-09-02T15:19:52.200Z"}
```

`comment` is optional and may be `null`; a blank one is stored as `null` rather than as an empty string, so a client has one thing to check.

**The same line can be kept twice** - under a different `client_id`. Two readings of the same piece can mark the same sentence, and the second is not a mistake to refuse:

```sh
curl -X POST http://127.0.0.1:8084/api/quotes   -H 'content-type: application/json'   -d '{"client_id": "9d3b81c0-2f45-4c88-b7e6-31a0d5e79b62", "piece_id": "02-history/the-salt-road", "paragraph": 1, "text": "The caravan never reached the coast that season.", "comment": null}'
```

```json
{"id": "9d3b81c0-2f45-4c88-b7e6-31a0d5e79b62", "piece_id": "02-history/the-salt-road", "paragraph": 1, "text": "The caravan never reached the coast that season.", "comment": null, "created_at": "2026-09-02T15:21:18.476Z"}
```

**Sending the same one twice keeps it once.** A connection dropped mid-delivery leaves the app unsure whether the quote landed, so it retries; the second arrival answers with the row already stored, down to its `created_at`:

```sh
curl -X POST http://127.0.0.1:8084/api/quotes   -H 'content-type: application/json'   -d '{"client_id": "1f7c2a3e-5b64-4e21-9a0d-6c8f2b91d4a7", "piece_id": "19-letters/the-lighthouse-letters", "paragraph": 1, "text": "She writes to him from the mainland, once a month, whatever the sea allows.", "comment": "this is the mechanism"}'
```

```json
{"id": "1f7c2a3e-5b64-4e21-9a0d-6c8f2b91d4a7", "piece_id": "19-letters/the-lighthouse-letters", "paragraph": 1, "text": "She writes to him from the mainland, once a month, whatever the sea allows.", "comment": "this is the mechanism", "created_at": "2026-09-02T15:19:52.200Z"}
```

A quote with no text is a mis-tap the app sent, not a server failure, and saying so as a `400` lets it tell the difference:

```sh
curl -X POST http://127.0.0.1:8084/api/quotes   -H 'content-type: application/json'   -d '{"client_id": "aa", "piece_id": "02-history/the-salt-road", "paragraph": 0, "text": "   ", "comment": null}'
```

```json
{"error":"a quote needs some text"}
```

A quote on a piece that is not in the library is `404`:

```sh
curl -X POST http://127.0.0.1:8084/api/quotes   -H 'content-type: application/json'   -d '{"client_id": "bb", "piece_id": "02-history/nope", "paragraph": 0, "text": "a line", "comment": null}'
```

```json
{"error":"no such piece"}
```

## `POST /api/quotes/{id}`

Changes what the reader said about a quote. Answers `204`. The `{id}` is the one the app minted when it kept the line, so it can say this about a highlight the stand has not heard of yet.

```sh
curl -i -X POST http://127.0.0.1:8084/api/quotes/1f7c2a3e-5b64-4e21-9a0d-6c8f2b91d4a7 \
  -H 'content-type: application/json' -d '{"comment":"Twenty years on, and still the same hand."}'
```

```
HTTP/1.1 204 No Content
```

`null` - or a blank string - takes the comment back:

```sh
curl -X POST http://127.0.0.1:8084/api/quotes/1f7c2a3e-5b64-4e21-9a0d-6c8f2b91d4a7 \
  -H 'content-type: application/json' -d '{"comment":null}'
```

Only the comment can be changed. The text and the paragraph are what the reader selected, and a quote whose words could be edited would no longer be a quote.

A quote that is gone answers `404` rather than pretending:

```sh
curl -X POST http://127.0.0.1:8084/api/quotes/00000000-0000-0000-0000-000000000000 \
  -H 'content-type: application/json' -d '{"comment":"x"}'
```

```json
{"error":"no such quote"}
```

The app can be holding a stale list - a quote removed on the phone, commented on from the desktop - and this is how it finds out.

## `DELETE /api/quotes/{id}`

Removes a quote. Answers `204`.

```sh
curl -i -X DELETE http://127.0.0.1:8084/api/quotes/9d3b81c0-2f45-4c88-b7e6-31a0d5e79b62
```

```
HTTP/1.1 204 No Content
```

Removing it twice is `404`, not a second success:

```sh
curl -X DELETE http://127.0.0.1:8084/api/quotes/9d3b81c0-2f45-4c88-b7e6-31a0d5e79b62
```

```json
{"error":"no such quote"}
```

## `GET /api/topics`

What could be written: the author's plan, as shelves of topics.

```sh
curl http://127.0.0.1:8084/api/topics
```

```json
{
  "shelves": [
    {
      "id": "01-paradoxes",
      "title": "01 — Paradoxes",
      "topics": [
        {
          "id": "01-paradoxes/the-unfinished-map",
          "title": "The Unfinished Map",
          "section": "01 — Paradoxes"
        },
        {
          "id": "01-paradoxes/the-weighing-room",
          "title": "The Weighing Room",
          "section": "01 — Paradoxes"
        }
      ]
    },
    {
      "id": "02-history",
      "title": "02 — History",
      "topics": [
        {
          "id": "02-history/the-frozen-fleet",
          "title": "The Frozen Fleet",
          "section": "02 — History"
        }
      ]
    }
  ]
}
```

The plan is a markdown file published beside the library as `topics.md`, in the shape the author already writes: `## NN — Shelf` for a shelf, `- [ ] Title` for a topic. Sub-headings inside a shelf are flattened - they organise the author's own filing, and a reader pointing at a topic does not need to know which drawer it came from.

**A topic that has been written is not offered.** It left the plan for the library, and asking for something that already exists is not a request. The same goes for a stand with no plan published: `shelves` comes back empty, which is not an error.

Ids are derived from the shelf and the title, the way a piece id is. One shelf can hold the same title twice - the real plan does - and the second gets a `-2` suffix rather than colliding with the first.

## `GET /api/requests`

Everything the reader has asked for, newest first.

```sh
curl http://127.0.0.1:8084/api/requests
```

```json
[
  {
    "topic_id": "01-paradoxes/the-unfinished-map",
    "title": "The Unfinished Map",
    "section": "01 — Paradoxes",
    "asked_at": "2026-09-02T22:20:55.585Z",
    "heard_at": null
  }
]
```

Each request carries the **words** of the topic as well as its id. A topic that gets written leaves the plan, taking its title with it; a request that outlived its topic would otherwise be an id nobody can read - including in the export the author reads.

`heard_at` is when the author first had the request in hand, or `null` while it is only asked for - see [`POST /api/requests/{shelf}/{topic}/heard`](#post-apirequestsshelftopicheard). A request lives in three states: **asked**, **heard**, and gone once it is written or taken back.

## `POST /api/requests/{shelf}/{topic}`

Asks for a topic to be written. Answers `204`.

```sh
curl -i -X POST http://127.0.0.1:8084/api/requests/01-paradoxes/the-unfinished-map   -H 'content-type: application/json' -d '{}'
```

```
HTTP/1.1 204 No Content
```

An optional `asked_at` carries the device clock, as everywhere else (ADR 0003): it orders the list and is the request's date, so one made on a train is dated by the train.

**Asking twice is asking once.** There is nothing a second request could mean that the first does not already say, and a count would turn one reader's list into a poll with one voter.

A topic the plan does not offer is `404` rather than a stored row:

```sh
curl -X POST http://127.0.0.1:8084/api/requests/01-paradoxes/nothing-like-this   -H 'content-type: application/json' -d '{}'
```

```json
{"error":"no such topic"}
```

That matters more than it looks: a request the author cannot act on would sit in the export looking exactly like one they could.

## `DELETE /api/requests/{shelf}/{topic}`

Takes a request back. Answers `204`, or `404` when there was nothing to take back - which is how an app with a stale list finds out.

A request taken back and asked for again is a new request: it starts unheard.

## `POST /api/requests/{shelf}/{topic}/heard`

Records that the author has a request in hand. Answers `204`, or `404` when there is no such request.

```sh
curl -i -X POST http://127.0.0.1:8084/api/requests/01-paradoxes/the-unfinished-map/heard
```

```
HTTP/1.1 204 No Content
```

Called by whatever carries requests to the author - the merge that writes them into the vault - once it has delivered one. The next delivery passes over a heard request, and the reader's list says **heard** instead of **asked**.

Without it a request had two states, asked and gone, and the one between them lived nowhere: the author has it and has not written it yet. Kept on the author's side, in a list of things to write that gets sorted and emptied, every merge brought the same requests back as new.

**The first hearing stays.** A delivery is rerun whenever the merge is, and the day a request first reached the author is the one that means something. A repeat is not a change, so it does not bring the request back into an [incremental export](#only-what-changed) either.

Asking again for a heard topic leaves it heard - asking twice is asking once.

## `GET /api/bookmarks`

Every piece the reader marked, newest first.

```sh
curl http://127.0.0.1:8084/api/bookmarks
```

```json
[
  {
    "piece_id": "02-history/the-salt-road",
    "kind": "song",
    "marked_at": "2026-09-02T21:16:25.043Z"
  },
  {
    "piece_id": "19-letters/the-lighthouse-letters",
    "kind": "loved",
    "marked_at": "2026-09-02T21:16:25.041Z"
  }
]
```

There are four kinds and they are fixed: `loved`, `return`, `song`, `reread`. A set the reader could define would buy a settings screen in exchange for flexibility one reader rarely wants; adding a fifth is a migration, not a redesign.

A bookmark is not a kept line. A quote is a sentence worth keeping; a bookmark is a whole piece worth coming back to, and a piece carries one.

## `POST /api/bookmarks/{section}/{piece}`

Marks a piece, or changes which kind it carries. Answers `204`.

```sh
curl -i -X POST http://127.0.0.1:8084/api/bookmarks/02-history/the-salt-road   -H 'content-type: application/json' -d '{"kind":"song"}'
```

```
HTTP/1.1 204 No Content
```

| Field | Meaning |
| --- | --- |
| `kind` | One of `loved`, `return`, `song`, `reread`. |
| `marked_at` | When the device recorded this, as an ISO 8601 timestamp. |

`marked_at` works exactly as it does for [progress](#post-apiprogresssectionpiece): a mark delivered from an offline queue does not overwrite a newer one. It is also the mark's date - when the reader marked it, not when the stand heard.

**One piece has one mark.** Marking a piece `loved` that was already `reread` changes the kind rather than adding a second row - a reader who does that means the newer one.

A kind the app cannot draw is refused rather than stored:

```sh
curl -X POST http://127.0.0.1:8084/api/bookmarks/02-history/the-salt-road   -H 'content-type: application/json' -d '{"kind":"favourite"}'
```

```json
{"error":"no such bookmark kind: favourite"}
```

`400`. A typo in a client would otherwise become a colour no screen knows and a filter nothing matches. A mark on a piece that is not in the library is `404`, the same as everywhere else.

## `DELETE /api/bookmarks/{section}/{piece}`

Takes the mark off. Answers `204`, or `404` when there was nothing to take off - which is how an app holding a stale list finds out.

```sh
curl -i -X DELETE http://127.0.0.1:8084/api/bookmarks/02-history/the-salt-road
```

## `GET /api/reactions`

How the pieces landed, newest first.

```sh
curl http://127.0.0.1:8084/api/reactions
```

```json
[
  {
    "piece_id": "02-history/the-salt-road",
    "kind": "struck",
    "felt_at": "2026-09-06T23:14:54.922Z"
  }
]
```

There are two kinds and they are fixed: `good` and `struck`. They are not degrees of one scale - `good` says the piece works, `struck` says it did something to the reader, and that second one is what an author writes for and cannot see from a word count.

There is no negative kind. A piece that did not land already says so twice over: it sits unfinished in the reading state, and it has no reaction at all.

## `POST /api/reactions/{section}/{piece}`

Records how a piece landed, or changes the reaction it carries. One reaction per piece: reacting again means the newer one.

```sh
curl -i -X POST http://127.0.0.1:8084/api/reactions/02-history/the-salt-road   -H 'content-type: application/json' -d '{"kind":"struck"}'
```

```http
HTTP/1.1 204 No Content
```

`felt_at` is optional and carries the device clock, so a reaction drained from an offline queue does not overwrite a newer one - and it is the reaction's date, when it was felt rather than when it arrived.

A kind outside the two is refused:

```sh
curl -X POST http://127.0.0.1:8084/api/reactions/02-history/the-salt-road   -H 'content-type: application/json' -d '{"kind":"meh"}'
```

```json
{"error":"no such reaction kind: meh"}
```

`400`. A reaction to a piece that is not in the library is `404`, the same as everywhere else.

## `DELETE /api/reactions/{section}/{piece}`

Takes the reaction back. Answers `204`, or `404` when there was nothing to take back.

## `GET /api/typos`

Every misspelling the reader reported and has not withdrawn, newest first.

```sh
curl http://127.0.0.1:8084/api/typos
```

```json
[
  {
    "id": "9a3f-typo",
    "piece_id": "02-history/the-salt-road",
    "quoted": "the carvan's ledger",
    "paragraph": 1,
    "spotted_at": "2026-09-06T23:15:00.878Z",
    "found": [
      { "paragraph": 1, "source": "By spring **the carvan's ledger** was the only record left of the route." }
    ]
  }
]
```

| Field | Meaning |
| --- | --- |
| `quoted` | The words as the reader selected them - the visible text, with no markers. |
| `paragraph` | Where they were when the reader saw them, counted from zero. A hint. |
| `spotted_at` | When the device saw it. |
| `found` | Every paragraph of the piece as it is published now whose visible text holds the words, with `source`: that paragraph as written in the file, markers and all. Whitespace is compared collapsed, the way a browser draws it. |

**`found` is what the author searches the vault for.** The reader selects rendered text and the file holds markdown, so `the carvan's ledger` selected across a bold word is not in the file as typed; the paragraph it was found in is. One entry is the ordinary case. **None**: the words are not in the published text any more - corrected and published since - or the selection ran across two paragraphs. **More than one**: the words alone do not say which, and `paragraph` is the tiebreak for the eye.

**`quoted` is the report; `paragraph` is a hint.** A position alone would send the author hunting: paragraphs shift whenever a piece is edited, and by the time a report is read the number may point at different words. The words themselves are findable by search in the file no matter how the piece moved since.

The server never edits the library ([ADR 0002](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0002-content-as-files.md)). A typo is reported, not corrected: the author fixes it in the vault, where the text lives.

## `POST /api/typos`

Reports a misspelling.

```sh
curl -X POST http://127.0.0.1:8084/api/typos   -H 'content-type: application/json'   -d '{"client_id":"9a3f-typo","piece_id":"02-history/the-salt-road","paragraph":1,"quoted":"the carvan's ledger","spotted_at":"2026-09-06T23:15:00.878Z"}'
```

```json
{
  "id": "9a3f-typo",
  "piece_id": "02-history/the-salt-road",
  "quoted": "the carvan's ledger",
  "paragraph": 1,
  "spotted_at": "2026-09-06T23:15:00.878Z"
}
```

`201`. Like a kept line, the id is minted by the device ([ADR 0003](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0003-offline-first.md)): a report written away from home is the reader's to withdraw long before the stand hears about it, and a delivery retried after a dropped connection lands once. Posting the same `client_id` twice returns the stored report rather than making a second.

`spotted_at` is optional and carries the device clock: a report made on a train is dated by the train, not by the evening it reached the stand. Without it the stand dates the report itself.

A report with no words is `400`: the author would get a position and nothing to search for.

## `DELETE /api/typos/{id}`

Withdraws a report. Answers `204`, or `404` when there was nothing to withdraw.

## `GET /api/report`

What the reading looked like: how the pieces landed, and where they lost the reader.

```sh
curl http://127.0.0.1:8084/api/report
```

```json
{
  "read": 0,
  "unfinished": 1,
  "untouched": 0,
  "good": 0,
  "struck": 1,
  "typos": 1,
  "abandoned": [
    {
      "piece_id": "02-history/the-salt-road",
      "title": "The Salt Road",
      "paragraph": 1,
      "paragraphs": 3,
      "through": 0.3333333333333333,
      "updated_at": "2026-09-03T20:11:00.000Z"
    }
  ]
}
```

**Nothing here is collected.** Every number is read out of the reading state, the reactions and the library, all of which were being written anyway. It is computed on the way out rather than kept, because a stored statistic is one that can come to disagree with the thing it counts.

`through` is the point of the list. A piece given up on two paragraphs in and one given up on at the last are the same row of text and completely different problems, and only the fraction tells them apart. The list is ordered furthest-from-the-end first: the piece that lost the reader earliest is the one whose opening is worth rereading.

**A piece counts as abandoned only a day after the reader was last in it.** Without that gap the report would open with whatever is being read right now, which is not a piece that failed - it is a piece in progress.

A piece that has left the library leaves the report with it, and so does its row from every count: `read`, `unfinished` and `untouched` are counted against what is on the shelf, so the three add up to the library. The author cannot act on a title that no longer exists, though the reading state keeps the row.

## `GET /api/journal`

What the reading adds up to over time, for the reader: the months, the review schedule, and which piece was in hand on which day.

```sh
curl 'http://127.0.0.1:8084/api/journal?offset=-180'
```

```json
{
  "months": [
    {
      "month": "2026-09",
      "read": 2,
      "words": 2286,
      "recalled": 0
    }
  ],
  "scheduled": 2,
  "recalled": 0,
  "history": [
    {
      "day": "2026-09-07",
      "piece_id": "01-paradoxes/the-borrowed-hour",
      "title": "The Borrowed Hour",
      "opened_at": "2026-09-07T17:49:57.000Z",
      "times": 1
    },
    {
      "day": "2026-09-02",
      "piece_id": "01-paradoxes/the-ship-that-waited",
      "title": "The Ship That Waited",
      "opened_at": "2026-09-02T09:00:00.000Z",
      "times": 2
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `months` | Newest first; a month with nothing in it is not listed. `read` is pieces finished in the month, by the day each was first finished; `words` is their length as the library has it now; `recalled` is pieces whose review schedule ended in the month - read, then recalled a day, a week and a month later. |
| `scheduled` | Pieces still in the review schedule. |
| `recalled` | Pieces carried through the whole schedule, ever. |
| `history` | One line per piece per day, newest first, at most 200 lines. `opened_at` is the first opening that day, in UTC; `times` is how many times that day. |

**`offset` is the device's clock, in minutes east of UTC** - `-180` for a reader three hours west, `600` for one ten hours east. The stand stamps everything in UTC, and a piece finished at eleven at night would otherwise be journalled under tomorrow, and the last day of a month under the next one. Days and months follow the offset; the stamps themselves are not shifted. Omitted, it is `0`, which is what a script asking from nowhere in particular should get. A value past fourteen hours either way is `400`.

Like the report, **nothing here is stored**: the months are read from the reading state and the schedules, the history from the log of openings that `POST /api/progress` writes, and the words from the library. A piece that has left the library still counts as read in its month - it was - but weighs no words and leaves the history, because a line with an id in place of a title says nothing.

Openings of one piece on one day are one line. A reader who put the phone down three times over breakfast opened the piece once as far as a journal is concerned; `times` keeps the count.

## `GET /api/reviews`

The schedule of returns: every card still to come, soonest first, each with the day it is due.

```sh
curl http://127.0.0.1:8084/api/reviews
```

```json
{
  "cards": [
    {
      "due_on": "2026-09-08",
      "one_liner": "The lamp was for ships. She lit it for him.",
      "piece_id": "19-letters/the-lighthouse-letters",
      "step": 1,
      "title": "The Lighthouse Letters"
    }
  ]
}
```

A card is the piece's title and the line it wants remembered - never its text. Every novella ends with the line its author wrote for exactly this purpose, and a card showing the prose would answer its own question ([ADR 0004](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0004-fixed-review-schedule.md)).

`step` is which return this is, of three. `due_on` is a calendar date, set by the stand's clock in UTC when the piece was finished or last answered. A schedule carried through its third return has no day left and is not listed.

**Which cards are due today is the app's to say.** It shows every card due **today or earlier** by the device's own calendar, so a reader who was away for a week finds the backlog rather than an empty screen that quietly dropped six days. The whole schedule is sent, not today's part of it, because a phone keeps this answer for the road: when the stand picked the day, a phone three days into a trip offered the cards of the morning it left.

A piece renamed in the vault is skipped rather than drawn as a card with no text. The row survives and the export still carries it.

## `POST /api/reviews/{section}/{piece}`

Answers a card. Answers `204`.

```sh
curl -i -X POST http://127.0.0.1:8084/api/reviews/02-history/the-salt-road   -H 'content-type: application/json' -d '{"again":false}'
```

```
HTTP/1.1 204 No Content
```

The card then moves to its next return, a week on:

```sh
curl http://127.0.0.1:8084/api/reviews
```

```json
{
  "cards": [
    {
      "due_on": "2026-09-15",
      "one_liner": "The salt was the road.",
      "piece_id": "02-history/the-salt-road",
      "step": 2,
      "title": "The Salt Road"
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `again` | `false` retires this return and sets the next one; `true` keeps the piece's place and brings it back tomorrow. |
| `at` | Optional: when the device answered. The next date counts from this day, so a card answered on a train on Monday and delivered on Wednesday is due again by Monday's schedule. Without it the stand counts from its own day. |

`true` is what the app sends when the reader opens the piece from a card. Going back to read something is not the same as having recalled it, so the step is not retired - and it is not counted as a failure either, which would reset a month of schedule for being curious.

A piece with no schedule - never finished, or marked unread on another device - is `404` rather than a silent success, so an app holding a stale card finds out:

```sh
curl -X POST http://127.0.0.1:8084/api/reviews/19-letters/the-lighthouse-letters   -H 'content-type: application/json' -d '{"again":false}'
```

```json
{"error":"no such review"}
```

## `GET /api/export`

Everything the reader has left behind, in one document.

```sh
curl http://127.0.0.1:8084/api/export
```

```json
{
  "exported_at": "2026-09-02T22:20:55.648Z",
  "since": null,
  "version": "0.15.1",
  "reading": [
    {
      "piece_id": "19-letters/the-lighthouse-letters",
      "status": "read",
      "paragraph": 0,
      "updated_at": "2026-09-02T22:20:55.321Z",
      "read_at": "2026-09-02T22:20:55.321Z"
    },
    {
      "piece_id": "02-history/the-salt-road",
      "status": "reading",
      "paragraph": 7,
      "updated_at": "2026-09-02T22:20:55.384Z",
      "read_at": null
    }
  ],
  "notes": [
    {
      "piece_id": "02-history/the-salt-road",
      "body": "Salt in June, and a whole trade route after it.",
      "updated_at": "2026-09-02T22:20:55.444Z"
    },
    {
      "piece_id": "19-letters/the-lighthouse-letters",
      "body": "The letters ran longer than either of their lives.",
      "updated_at": "2026-09-02T22:20:55.413Z"
    }
  ],
  "quotes": [
    {
      "id": "1f7c2a3e-5b64-4e21-9a0d-6c8f2b91d4a7",
      "piece_id": "19-letters/the-lighthouse-letters",
      "paragraph": 1,
      "text": "She writes to him from the mainland, once a month, whatever the sea allows.",
      "comment": "Twenty years on, and still the same hand.",
      "created_at": "2026-09-02T22:20:55.490Z"
    },
    {
      "id": "9d3b81c0-2f45-4c88-b7e6-31a0d5e79b62",
      "piece_id": "02-history/the-salt-road",
      "paragraph": 1,
      "text": "The caravan never reached the coast that season.",
      "comment": "The drought that started it, 1815.",
      "created_at": "2026-09-02T22:20:55.460Z"
    }
  ],
  "reviews": [
    {
      "piece_id": "19-letters/the-lighthouse-letters",
      "done": 0,
      "due_on": "2026-09-03",
      "last_seen": null
    }
  ],
  "bookmarks": [
    {
      "piece_id": "02-history/the-salt-road",
      "kind": "song",
      "marked_at": "2026-09-02T22:20:55.553Z"
    },
    {
      "piece_id": "19-letters/the-lighthouse-letters",
      "kind": "loved",
      "marked_at": "2026-09-02T22:20:55.522Z"
    }
  ],
  "requests": [
    {
      "topic_id": "01-paradoxes/the-unfinished-map",
      "title": "The Unfinished Map",
      "section": "01 — Paradoxes",
      "asked_at": "2026-09-02T22:20:55.585Z"
    }
  ],
  "reactions": [
    {
      "piece_id": "02-history/the-salt-road",
      "kind": "struck",
      "felt_at": "2026-09-06T23:14:54.922Z"
    }
  ],
  "typos": [
    {
      "id": "9a3f-typo",
      "piece_id": "02-history/the-salt-road",
      "quoted": "the carvan's ledger",
      "paragraph": 1,
      "spotted_at": "2026-09-06T23:15:00.878Z"
    }
  ],
  "openings": [
    {
      "piece_id": "02-history/the-salt-road",
      "opened_at": "2026-09-02T22:20:55.301Z"
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `exported_at` | When the snapshot was taken, so a vault knows what it is merging. |
| `version` | The server that produced it. |
| `reading` | The rows `GET /api/progress` returns as `pieces`, without `changed` and the statistics, which are derived. |
| `notes` | What `GET /api/notes` returns. |
| `quotes` | What `GET /api/quotes` returns. |
| `reactions` | What `GET /api/reactions` returns. |
| `typos` | What `GET /api/typos` returns. |
| `openings` | Every opening on record, oldest first: the rows [the journal](#get-apijournal) collapses to a line per piece per day. The rows themselves, because a restore has to put back what was there and not a summary of it. |

A reader who has done nothing gets the same shape with empty arrays and a real `exported_at`.

**One document rather than an endpoint per kind.** This is read by a script that writes the result back into markdown in a vault, and that script needs the three kinds to be from the same moment: a quote whose piece was finished between two requests would be filed under a reading state that no longer matched it. A snapshot taken in one request is what makes it safe to run at any time, including while somebody is reading.

The report is deliberately not in it either, for the same reason as the statistics below: it is derived from these rows and from the library, and a document carrying both the facts and a summary of them would have two answers to keep in agreement.

The statistics are deliberately not in it. `read`, `words` and `streak` are derived from these rows and from the library, and a document carrying both the facts and a summary of them would have two answers to keep in agreement.

Nothing here is the library's. The markdown files are never written ([ADR 0002](https://github.com/lacodda/rhapsod/blob/main/docs/adr/0002-content-as-files.md)); this endpoint is how what a reader made of them gets back out. The scripts that call it are in [Taking your marks back to the vault](/rhapsod/guides/exporting-marks/).

### Only what changed

`?since=` takes an `exported_at` from a previous run and leaves out everything that has not changed since. The ritual that folds marks into the vault does not rewrite three hundred files to carry two edits.

```sh
curl 'http://127.0.0.1:8084/api/export?since=2026-09-02T17:52:11.417Z'
```

```json
{
  "exported_at": "2026-09-02T17:42:02.010Z",
  "since": "2026-09-02T17:42:02.006Z",
  "version": "0.15.1",
  "reading": [],
  "notes": [
    {
      "piece_id": "02-history/the-salt-road",
      "body": "Salt in June, and a whole trade route after it. Added a line later.",
      "updated_at": "2026-09-02T17:42:02.008Z"
    }
  ],
  "quotes": [],
  "reviews": []
}
```

The bound is echoed back as `since`, so a script can tell an incremental document from a full one without remembering what it asked for. `null` there means the export is everything.

What counts as changed differs by kind, and the differences are deliberate:

| Kind | Changed when |
| --- | --- |
| `reading` | The position moved, or the piece was finished or unfinished. |
| `notes` | The note was written, rewritten or cleared. |
| `quotes` | The line was kept **or its comment was edited** - an edit long after the keeping still counts, or the vault would hold a stale comment forever while every export reported success. |
| `reviews` | The schedule was created by finishing a piece, or moved by an answer. A schedule enrolled but never answered is included: keying on the answer would hide every piece that was finished and not yet recalled. |
| `openings` | The opening happened after the bound. An opening is never edited, so the moment itself is the change. |

A deletion is the one thing an incremental export cannot report: a removed quote is simply absent, and absence is what an unchanged row looks like too. A merge script that has to notice removals asks for a full export, which is what omitting `since` gives it.

## Failures

| Condition | Status | Body |
| --- | --- | --- |
| Unknown shelf | `404` | `{"error":"no such section"}` |
| Unknown piece, reading it or reporting progress, a note or a quote on it | `404` | `{"error":"no such piece"}` |
| A quote that is gone, commenting on it or removing it | `404` | `{"error":"no such quote"}` |
| Keeping a quote with no text in it | `400` | `{"error":"a quote needs some text"}` |
| Unknown path under `/api` | `404` | `{"error":"no such endpoint"}` |
| No session on a locked stand | `401` | `{"error":"sign in to read"}` |
| The wrong password | `401` | `{"error":"that is not the password"}` |
| Signing in to an open stand | `400` | `{"error":"this stand has no password"}` |
| `RHAPSOD_PASSWORD_HASH` is not a valid PHC string | `500` | `{"error":"the stand's password is misconfigured"}` |
| The library could not be re-read | `500` | `{"error":"the library could not be read"}` |
| Database unreachable (health only) | `503` | `{"status":"degraded",...}` |

A hash the server cannot parse is a deployment error, not a wrong password. Reading it as one would leave the owner typing the right password forever against a server that cannot check it, so it is `500` and the log names the variable.

The API never falls through to the reading app. Every path outside `/api` serves the app so that a deep link into a piece loads it, but a misspelled endpoint has to look like a mistake rather than like a page:

```sh
curl -i http://127.0.0.1:8084/api/nope
```

```json
{"error":"no such endpoint"}
```
