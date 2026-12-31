/**
 * A stand for the road gate: the built app, and an API that can be switched off.
 *
 * Not the real server. The gate is about what the browser and the service
 * worker do - whether the worker registers, whether it fills the cache,
 * whether the app opens with the stand out of reach - and none of that is
 * about how the JSON was produced. Using the Rust binary here would mean a
 * Rust toolchain and a published library in a job that is testing a browser.
 *
 * What it must match exactly is the shape of the paths, because those are the
 * contract the worker caches against: `/api/library`, `/api/topics` and
 * `/api/pieces/<section>/<piece>`. A test that fetched different paths from
 * the real thing would pass while the reader's train was silent.
 */

import { createReadStream } from 'node:fs'
import { readFile, stat } from 'node:fs/promises'
import { createServer } from 'node:http'
import { extname, join, normalize } from 'node:path'
import { fileURLToPath } from 'node:url'

const DIST = fileURLToPath(new URL('../dist', import.meta.url))
const PORT = 8099

/** Two shelves, so the gate can prove a selection holds one and not the other. */
const SECTIONS = [
  { id: '01-physics', number: 1, title: 'Physics', pieces: 2 },
  { id: '02-myths', number: 2, title: 'Myths', pieces: 1 },
]

const PIECES = [
  {
    id: '01-physics/entropy',
    section: '01-physics',
    title: 'Entropy',
    written: '2026-01-02',
    words: 1200,
    // The file is called Sunlight and the piece Light: a link names the file.
    links: { 'Library/01 — Physics/Sunlight': '01-physics/light' },
  },
  { id: '01-physics/light', section: '01-physics', title: 'Light', written: '2026-01-03', words: 1100, links: {} },
  { id: '02-myths/icarus', section: '02-myths', title: 'Icarus', written: '2026-01-04', words: 1300, links: {} },
]

/** How many times each piece has been rewritten since the gate began. */
let rewritten = new Map()

/** A piece's version, as the real stand digests it: another text, another version. */
const rev = (piece) => `${piece.id}@${rewritten.get(piece.id) ?? 0}`

const summary = (piece) => ({ ...piece, one_liner: `One line about ${piece.title}.`, rev: rev(piece) })

/**
 * What an untouched reader's side looks like, per endpoint.
 *
 * Not one shape: `/api/reviews` answers `{cards}`, `/api/progress` answers a
 * record with statistics, and the rest answer bare lists. Handing back `[]`
 * for all of them let the app read `.cards` of undefined and die before
 * anything rendered - which every test then reported as its own locator
 * timing out, a long way from the cause.
 */
const EMPTY = {
  '/api/progress': { pieces: [], stats: { read: 0, words: 0, streak: 0 }, continue_with: null },
  '/api/reviews': { cards: [] },
  '/api/report': { read: 0, unfinished: 0, untouched: 0, good: 0, struck: 0, typos: 0, abandoned: [] },
  '/api/journal': { months: [], scheduled: 0, recalled: 0, history: [] },
}

/**
 * A piece with its text, in the shape the real stand sends: each paragraph
 * as runs of text (`src/inline.rs`). The second paragraph has a bold run in
 * the middle, because a line kept across one is what the reader keeps and
 * what used to be lost. The first piece is longer than a screen, for the tests
 * of where it opens.
 */
const whole = (piece) => ({
  ...summary(piece),
  paragraphs: [
    [{ text: `${piece.title} begins ${rewritten.has(piece.id) ? 'anew' : 'here'}.` }],
    [{ text: 'And carries on ' }, { text: 'for a paragraph', strong: true }, { text: ' or two.' }],
    ...Array.from({ length: piece.id === PIECES[0].id ? 40 : 0 }, (_, at) => [{ text: `One more, the ${at + 3}th.` }]),
  ],
  neighbours: Object.keys(piece.links).map((path) => [
    { text: path.split('/').at(-1), link: path },
    { text: ' - the other end of it.' },
  ]),
  song: [],
  reference: [],
})

/**
 * Whether the stand answers at all.
 *
 * The gate turns this off to play being on a train: the browser, its caches
 * and the worker are left exactly as they were, and the stand goes away -
 * which is what actually happens when the reader leaves the house. All of it,
 * the app as well as the API: the stand is what serves the app, and a switch
 * that cut only the API kept handing out the scripts the worker had never
 * held, so a phone that opened to a blank screen on the train passed here.
 */
let reachable = true

/**
 * Whether this stand asks for a password, and whether this browser has one.
 *
 * `open` is a stand without a password - what most of the gate runs against.
 * `live` has a password and a signed-in reader; `ended` is the same stand
 * after "Sign out everywhere", where every read and write of the reader's
 * side answers 401 until the reader signs in again.
 */
let session = 'open'

/** The note the reader wrote at home, before any test went anywhere. */
const HOME_NOTE = { piece_id: '02-myths/icarus', body: 'A note written at home.', updated_at: '2026-01-05T10:00:00.000Z' }

/** The reader's notes, by piece. Written to by the app, read back by the gate. */
let notes = new Map([[HOME_NOTE.piece_id, HOME_NOTE]])

/** Every write the stand accepted, in order, so a test can see what landed. */
let received = []

/** Pieces the stand fails to give, to play a refresh that falls short. */
let refused = new Set()

/**
 * How long the worker's script and the library index take to arrive, in
 * milliseconds.
 *
 * Zero unless a test asks. Together they set the order of a first visit: the
 * app reads the reader's marks at once, the worker takes the page when its
 * script has come, and the fill goes out when the index has. Which of the
 * last two lands first is the network's choice - a stand next door always
 * makes the same one, so a test that needs the other has to ask for it.
 */
let delays = { worker: 0, index: 0 }

/** Puts the stand back as the gate found it. */
function reset() {
  reachable = true
  session = 'open'
  notes = new Map([[HOME_NOTE.piece_id, HOME_NOTE]])
  received = []
  refused = new Set()
  rewritten = new Map()
  delays = { worker: 0, index: 0 }
}

/** Reads a request's JSON body, or `null` when there is none. */
async function bodyOf(request) {
  const chunks = []
  for await (const chunk of request) chunks.push(chunk)
  if (chunks.length === 0) return null
  try {
    return JSON.parse(Buffer.concat(chunks).toString('utf8'))
  } catch {
    return null
  }
}

/**
 * How long a piece takes to arrive.
 *
 * Enough that the library is still filling when the stand screen first draws
 * - the condition the reader is actually in, and the one an instant local
 * fill cannot reproduce.
 */
const PIECE_DELAY_MS = 700

const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.webmanifest': 'application/manifest+json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
}

function json(response, body, status = 200) {
  const payload = JSON.stringify(body)
  response.writeHead(status, { 'content-type': 'application/json; charset=utf-8', 'content-length': Buffer.byteLength(payload) })
  response.end(payload)
}

const server = createServer((request, response) => {
  void handle(request, response)
})

async function handle(request, response) {
  const url = new URL(request.url, `http://localhost:${PORT}`)
  const path = url.pathname

  // The switch itself, so a test can put the stand out of reach without
  // killing the process the browser is talking to.
  if (path === '/road/reachable') {
    reachable = url.searchParams.get('yes') !== 'no'
    json(response, { reachable })
    return
  }
  if (path === '/road/session') {
    session = url.searchParams.get('state') ?? 'open'
    json(response, { session })
    return
  }
  if (path === '/road/refuse') {
    refused.add(url.searchParams.get('path'))
    json(response, { refused: [...refused] })
    return
  }
  if (path === '/road/rewrite') {
    const piece = url.searchParams.get('piece')
    rewritten.set(piece, (rewritten.get(piece) ?? 0) + 1)
    json(response, { rewritten: [...rewritten] })
    return
  }
  if (path === '/road/delays') {
    delays = { worker: Number(url.searchParams.get('worker') ?? 0), index: Number(url.searchParams.get('index') ?? 0) }
    json(response, delays)
    return
  }
  if (path === '/road/reset') {
    reset()
    json(response, { reset: true })
    return
  }
  // What landed, read by the gate rather than by the app.
  if (path === '/road/received') {
    json(response, received)
    return
  }
  if (path === '/road/notes') {
    json(response, [...notes.values()])
    return
  }

  if (!reachable) {
    // Destroyed rather than answered with a status: a stand out of reach
    // does not reply, and a 503 would be a different thing to handle.
    request.destroy()
    return
  }

  if (path.startsWith('/api/')) {
    if (path === '/api/health') {
      json(response, { status: 'ok', version: '0.13.0', pieces: PIECES.length, indexed_seconds_ago: 12 })
      return
    }
    if (path === '/api/session') {
      if (request.method === 'POST') {
        // Any password will do: the gate is about what the app does once it
        // is let in, not about checking passwords.
        session = 'live'
        json(response, { open: false, reader: true })
        return
      }
      json(response, { open: session === 'open', reader: session !== 'ended' })
      return
    }
    // A stand whose sessions were ended answers nothing else until the reader
    // signs in again - the same 401 the real stand gives every guarded route.
    if (session === 'ended') {
      json(response, { error: 'sign in to read' }, 401)
      return
    }
    if (request.method === 'POST' || request.method === 'DELETE') {
      const body = await bodyOf(request)
      received.push({ method: request.method, path, body })
      if (request.method === 'POST' && path.startsWith('/api/notes/')) {
        const piece = path.slice('/api/notes/'.length)
        const text = typeof body?.body === 'string' ? body.body.trim() : ''
        if (text === '') notes.delete(piece)
        else notes.set(piece, { piece_id: piece, body: text, updated_at: new Date().toISOString() })
      }
      response.writeHead(204)
      response.end()
      return
    }
    if (path === '/api/notes') {
      json(response, [...notes.values()])
      return
    }
    if (path === '/api/library') {
      setTimeout(() => json(response, { sections: SECTIONS, pieces: PIECES.map(summary) }), delays.index)
      return
    }
    if (path === '/api/topics') {
      json(response, {
        shelves: [{ id: '01-physics', title: 'Physics', topics: [{ id: '01-physics/heat', title: 'Heat', section: '01-physics' }] }],
      })
      return
    }
    if (refused.has(path)) {
      json(response, { error: 'the stand could not read this piece' }, 500)
      return
    }
    if (path.startsWith('/api/pieces/')) {
      const piece = PIECES.find((held) => held.id === path.slice('/api/pieces/'.length))
      if (!piece) {
        json(response, { error: 'no such piece' }, 404)
        return
      }
      // Slowly, on purpose. On the real stand the fill is 62 pieces over a
      // home network and finishes well after the screen has drawn; here it
      // is three files off a local disk and would finish before the first
      // render, which hid a stale verdict that a reader saw for minutes.
      setTimeout(() => json(response, whole(piece)), PIECE_DELAY_MS)
      return
    }
    // The rest of the reader's side starts empty - but empty has a different
    // shape per endpoint, and answering the wrong one crashes the app on the
    // first render rather than failing any assertion here.
    json(response, EMPTY[path] ?? [])
    return
  }

  await serve(path, response)
}

/** The built app. Anything that is not a file is the app's own entry point. */
async function serve(path, response) {
  const wanted = normalize(join(DIST, path === '/' ? 'index.html' : path))
  // A path that climbs out of dist is not a file this stand has.
  const file = wanted.startsWith(DIST) ? wanted : join(DIST, 'index.html')
  let target = file
  try {
    const found = await stat(file)
    if (!found.isFile()) target = join(DIST, 'index.html')
  } catch {
    // A client route: every one of them is the same document.
    target = join(DIST, 'index.html')
  }
  const type = TYPES[extname(target)] ?? 'application/octet-stream'
  // The worker must not be served from the browser's HTTP cache, or a test
  // would register the one a previous run left behind.
  const headers = { 'content-type': type, 'cache-control': 'no-cache' }
  if (extname(target) === '.js' && target.endsWith('sw.js')) {
    // Chrome refuses a worker whose script is served with the wrong type.
    headers['service-worker-allowed'] = '/'
    if (delays.worker > 0) await new Promise((resolve) => setTimeout(resolve, delays.worker))
  }
  response.writeHead(200, headers)
  createReadStream(target).pipe(response)
}

// Fail loudly if the app was never built: an empty dist would let every test
// "pass" against a 404 page.
try {
  await readFile(join(DIST, 'index.html'))
} catch {
  console.error('dist/index.html is missing - run `pnpm build` before the road gate')
  process.exit(1)
}

server.listen(PORT, () => {
  console.log(`road stand on http://localhost:${PORT}`)
})
