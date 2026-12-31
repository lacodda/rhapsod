/**
 * What the server offers, and the one place that talks to it.
 *
 * The whole index arrives in a single request: the reading app is meant to work
 * on a phone with no way to reach the stand, so it holds the library in memory
 * from the first screen and asks for a piece's text only when it is opened.
 *
 * Reads go over the wire and fail when the stand is away - the service worker
 * answers them from its cache instead. Writes never fail: they go into the
 * local queue and are delivered when the stand comes back (ADR 0003).
 */

import { fromCache } from '@/offline'
import { enqueue, mintId, type Change } from '@/queue'
import { drain, sawServer } from '@/sync'

/** A shelf of the library. */
export interface Section {
  id: string
  number: number | null
  title: string
  pieces: number
}

/** A piece as it appears in a list: everything but the text. */
export interface PieceSummary {
  id: string
  section: string
  title: string
  written: string | null
  words: number
  one_liner: string | null
  /**
   * Which version of the piece this is. Sent back with "read", so the stand
   * knows which text that was, and compared with the copy the worker holds.
   */
  rev?: string
  /** Where the links in its text lead: the path as written, and the id. */
  links?: Record<string, string>
}

/**
 * A run of text that looks one way.
 *
 * The stand reads the format's light markdown - `**strong**`, `*emphasis*`,
 * `[[path|caption]]` - and sends what a reader sees, so this app draws text
 * rather than parsing it (see `src/inline.rs`). A link carries the path as
 * written; whether it leads anywhere is this device's to say, from the library
 * it holds.
 */
export interface Span {
  text: string
  strong?: boolean
  em?: boolean
  link?: string
}

/** A block of text - a paragraph, a list item - as its runs. */
export type Runs = Span[]

/** A piece with its text. */
export interface Piece extends PieceSummary {
  paragraphs: Runs[]
  neighbours: Runs[]
  song: Runs[]
  /** The reference block: what the piece is about, stated plainly. */
  reference: Runs[]
}

/** The index: the shelves and everything on them. */
export interface LibraryIndex {
  sections: Section[]
  pieces: PieceSummary[]
}

/** How far the reader got with one piece. */
export interface ReadingState {
  piece_id: string
  status: 'reading' | 'read'
  paragraph: number
  updated_at: string
  /**
   * For a finished piece whose text has changed since: the paragraphs that
   * differ. Absent when it is the text that was read; empty when something
   * changed and there is no paragraph to point at.
   */
  changed?: number[]
  read_at: string | null
}

/** What the reader has read. */
export interface Stats {
  read: number
  words: number
  streak: number
}

/** Everything the reader has read, and what it adds up to. */
export interface Progress {
  pieces: ReadingState[]
  stats: Stats
  continue_with: string | null
}

/** A note on one piece, in the reader's own words. */
export interface Note {
  piece_id: string
  body: string
  updated_at: string
}

/** A line the reader kept, with an optional comment of their own. */
export interface Quote {
  /**
   * Minted on the device that kept the line, not assigned by the server.
   *
   * A highlight made on a train has to be commented on and removed there too,
   * hours before the stand hears about it - which an id handed out by the
   * server could not give it (ADR 0003).
   */
  id: string
  piece_id: string
  paragraph: number
  text: string
  comment: string | null
  created_at: string
}

/** Something the author could write, from the published plan. */
export interface Topic {
  id: string
  title: string
  /** The shelf of the plan it would belong to. */
  section: string
}

/** A shelf of the plan. */
export interface TopicShelf {
  id: string
  title: string
  topics: Topic[]
}

/** The plan, as the app receives it. Empty when none was published. */
export interface Plan {
  shelves: TopicShelf[]
}

/** A topic the reader asked for. */
export interface Request {
  topic_id: string
  /** The title as it read when the request was made. */
  title: string
  section: string
  asked_at: string
  /**
   * When the author first had it in hand; absent or null while it is only
   * asked for. Lists held from before the stand knew this have no field.
   */
  heard_at?: string | null
}

/** The kinds a reaction can be. The server refuses anything else. */
export const REACTION_KINDS = ['good', 'struck'] as const

export type ReactionKind = (typeof REACTION_KINDS)[number]

/** How a piece landed. */
export interface Reaction {
  piece_id: string
  kind: ReactionKind
  felt_at: string
}

/** A misspelling the reader spotted. */
export interface Typo {
  id: string
  piece_id: string
  /** The words as selected: what the author searches the file for. */
  quoted: string
  paragraph: number
  spotted_at: string
}

/** A piece the reader started and put down. */
export interface Abandoned {
  piece_id: string
  title: string
  paragraph: number
  paragraphs: number
  /** How far in, 0 to 1. Computed on the server so the screen and the vault
   * report cannot disagree about what "half way" means. */
  through: number
  updated_at: string
}

/** What the reading looked like. */
export interface Report {
  read: number
  unfinished: number
  untouched: number
  good: number
  struck: number
  typos: number
  abandoned: Abandoned[]
}

/** The kinds a bookmark can be. The server refuses anything else. */
export const BOOKMARK_KINDS = ['loved', 'return', 'song', 'reread'] as const

export type BookmarkKind = (typeof BOOKMARK_KINDS)[number]

/** A piece the reader marked to find again. */
export interface Bookmark {
  piece_id: string
  kind: BookmarkKind
  marked_at: string
}

/** A piece in the schedule of returns. */
export interface Card {
  piece_id: string
  title: string
  /** The line the piece wants remembered: the whole of the card's front. */
  one_liner: string | null
  /** Which return this is, 1 to 3. */
  step: number
  /** The day the card is worth showing, `YYYY-MM-DD`. */
  due_on: string
}

/** Whether this browser may read, and whether it has to prove anything. */
export interface Session {
  open: boolean
  reader: boolean
}

/** One device signed in to the stand. */
export interface Device {
  /** What it is, in words: "Android phone", "Windows desktop", "a device". */
  device: string
  /** When it signed in, in UTC. */
  started: string
  /** When it was last used, in UTC. */
  seen: string
  /**
   * Whether this is the device asking.
   *
   * The field the list exists for: the others answer "what is signed in",
   * this one answers "which of these must I not sign out".
   */
  current: boolean
}

/** One month of reading, as the journal counts it. */
export interface Month {
  /** `YYYY-MM`, by the clock of the device that asked. */
  month: string
  read: number
  words: number
  /** Pieces whose review schedule ended in the month. */
  recalled: number
}

/** One piece on one day, in the journal. */
export interface Opened {
  /** `YYYY-MM-DD`, by the clock of the device that asked. */
  day: string
  piece_id: string
  title: string
  /** The first opening that day, in UTC. */
  opened_at: string
  /** How many times that day. */
  times: number
}

/** What the reading adds up to over time. */
export interface Journal {
  /** Newest first. */
  months: Month[]
  scheduled: number
  recalled: number
  /** Newest first. */
  history: Opened[]
}

/** What the server says about itself. */
export interface Health {
  status: string
  version: string
  pieces: number
  /** How long since the library was last indexed - since publishing last reached the stand. */
  indexed_seconds_ago: number
}

/**
 * A failed request, carrying what the reader needs to be told.
 *
 * The message is the one shown on screen, so it says what happened in the
 * reader's terms rather than repeating a status code.
 */
export class ApiError extends Error {
  readonly status: number

  constructor(message: string, status: number) {
    super(message)
    this.name = 'ApiError'
    this.status = status
  }
}

/** What a read is told when the stand cannot be reached. */
const OUT_OF_REACH = 'The library is out of reach. It comes back when you are home.'

/** How a read may be answered. */
interface ReadOptions {
  /**
   * Only the stand will do. Set where the answer is about the stand rather
   * than for showing: a refresh fetched against the worker's copy of the
   * index would refresh nothing and look as if it had worked.
   */
  fresh?: boolean
}

async function get<T>(path: string, { fresh = false }: ReadOptions = {}): Promise<T> {
  let response: Response
  try {
    response = await fetch(`/api${path}`)
  } catch {
    // The stand is a Pi at home: unreachable is the normal case on a train,
    // not an exception worth a stack trace.
    sawServer(false)
    throw new ApiError(OUT_OF_REACH, 0)
  }

  // An answer from the worker's copy is the worker answering, not the stand:
  // the reader is on the train however readable the piece is.
  if (fromCache(response)) {
    sawServer(false)
    if (fresh) throw new ApiError(OUT_OF_REACH, 0)
    return (await response.json()) as T
  }

  // The stand answered, whatever it said: a 404 is the server being there and
  // saying no, which is the opposite of being away.
  sawServer(true)
  if (!response.ok) {
    throw new ApiError(response.status === 404 ? 'There is nothing here.' : 'The library did not answer.', response.status)
  }
  return (await response.json()) as T
}

/**
 * Queues a change and asks for a delivery.
 *
 * The promise resolves once the change is in the local store, not once the
 * server has it: what the reader sees is their own action taking effect, and
 * that must not wait for a Pi on a network they may not be on.
 */
async function queue(change: Change): Promise<void> {
  // Never fails: a browser that will not keep the change on the device has
  // it held in the page instead, and the screens say so (see `queue.ts`).
  await enqueue(change)
  void drain()
}

/** The device's clock, as the server wants to read it. */
const now = (): string => new Date().toISOString()

export const fetchLibrary = (options?: ReadOptions): Promise<LibraryIndex> => get<LibraryIndex>('/library', options)

export const fetchPiece = (id: string): Promise<Piece> => get<Piece>(`/pieces/${id}`)

export const fetchHealth = (): Promise<Health> => get<Health>('/health')

export const fetchSession = (): Promise<Session> => get<Session>('/session')

export const fetchProgress = (): Promise<Progress> => get<Progress>('/progress')

/** The next unread piece, from another shelf when there is one. */
export const fetchNext = (after: string): Promise<{ next: PieceSummary | null }> =>
  get<{ next: PieceSummary | null }>(`/next?after=${encodeURIComponent(after)}`)

/**
 * Sends a request that has to happen now, rather than being queued.
 *
 * Signing in is the whole of this: a session cannot be established against a
 * stand that is not there, and a queued sign-in would be a promise to log in
 * later, which is not what the button says.
 */
async function send<T>(path: string, method: string, body?: unknown): Promise<T | null> {
  let response: Response
  try {
    response = await fetch(`/api${path}`, {
      method,
      headers: body === undefined ? undefined : { 'content-type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    })
  } catch {
    sawServer(false)
    throw new ApiError(OUT_OF_REACH, 0)
  }
  sawServer(true)
  if (!response.ok) {
    throw new ApiError(response.status === 401 ? 'Sign in to read.' : 'The library did not answer.', response.status)
  }
  return response.status === 204 ? null : ((await response.json()) as T)
}

export const fetchTopics = (): Promise<Plan> => get<Plan>('/topics')

export const fetchRequests = (): Promise<Request[]> => get<Request[]>('/requests')

/**
 * Asks for a topic to be written.
 *
 * Queued like every other change: a reader decides they want something while
 * reading, which is usually nowhere near the stand.
 */
export const askFor = (topic: Topic): Promise<void> =>
  queue({
    path: `/requests/${topic.id}`,
    method: 'POST',
    body: { asked_at: now() },
    // The title travels with the request so a list read back from the queue,
    // away from home, can still say what was asked for.
    context: { title: topic.title, section: topic.section },
  })

export const withdrawRequest = (topicId: string): Promise<void> =>
  queue({ path: `/requests/${topicId}`, method: 'DELETE', body: {} })

export const fetchBookmarks = (): Promise<Bookmark[]> => get<Bookmark[]>('/bookmarks')

/**
 * Marks a piece, or changes which kind of mark it carries.
 *
 * Queued like every other change: a piece is marked where it is read, which
 * is usually not where the stand is.
 */
export const setBookmark = (pieceId: string, kind: BookmarkKind): Promise<void> =>
  queue({ path: `/bookmarks/${pieceId}`, method: 'POST', body: { kind, marked_at: now() } })

export const clearBookmark = (pieceId: string): Promise<void> =>
  queue({ path: `/bookmarks/${pieceId}`, method: 'DELETE', body: {} })

/**
 * Every card still to come, soonest first. Which of them are due today is the
 * device's to say (see `useReviews.ts`).
 */
export const fetchSchedule = (): Promise<{ cards: Card[] }> => get<{ cards: Card[] }>('/reviews')

/**
 * Answers a card.
 *
 * Queued like every other change: recall happens on a phone, and the stand is
 * at home. `again` is the reader asking for the piece back rather than saying
 * they remember it. `at` is when: the next date counts from the answer, not
 * from the evening the queue reached the stand.
 */
export const answerCard = (pieceId: string, again: boolean): Promise<void> =>
  queue({ path: `/reviews/${pieceId}`, method: 'POST', body: { again, at: now() } })

export const fetchNotes = (): Promise<Note[]> => get<Note[]>('/notes')

export const fetchQuotes = (): Promise<Quote[]> => get<Quote[]>('/quotes')

/**
 * Writes the note on a piece.
 *
 * `base` is the text the edit started from - `null` when the note was not
 * known. The stand compares it with the note it has when the write arrives,
 * so text the reader never saw is kept rather than written over, whatever
 * the clocks say (see `settle_note` in `src/marks.rs`).
 */
export const saveNote = (id: string, body: string, base: string | null): Promise<void> =>
  queue({ path: `/notes/${id}`, method: 'POST', body: { body, marked_at: now(), base } })

/**
 * Keeps a line.
 *
 * The quote is returned as the app will hold it, without asking the server:
 * the id is minted here so the reader can comment on or remove a highlight
 * they made on a train, hours before the stand ever hears about it.
 */
export function keepQuote(quote: { piece_id: string; paragraph: number; text: string; comment: string | null }): Quote {
  const kept: Quote = {
    ...quote,
    id: mintId(),
    created_at: now(),
  }
  void queue({
    path: '/quotes',
    method: 'POST',
    body: { ...quote, client_id: kept.id, created_at: kept.created_at },
    context: { created_at: kept.created_at },
  })
  return kept
}

export const commentOnQuote = (id: string, comment: string | null): Promise<void> =>
  queue({ path: `/quotes/${id}`, method: 'POST', body: { comment } })

export const dropQuote = (id: string): Promise<void> => queue({ path: `/quotes/${id}`, method: 'DELETE', body: {} })

export const fetchReactions = (): Promise<Reaction[]> => get<Reaction[]>('/reactions')

export const setReaction = (pieceId: string, kind: ReactionKind): Promise<void> =>
  queue({ path: `/reactions/${pieceId}`, method: 'POST', body: { kind, felt_at: now() } })

export const clearReaction = (pieceId: string): Promise<void> =>
  queue({ path: `/reactions/${pieceId}`, method: 'DELETE', body: {} })

export const fetchTypos = (): Promise<Typo[]> => get<Typo[]>('/typos')

export const fetchReport = (): Promise<Report> => get<Report>('/report')

/**
 * The journal, with days and months by this device's clock.
 *
 * `offset` is minutes east of UTC. The stand stamps everything in UTC, and a
 * piece finished at eleven at night would otherwise be journalled under
 * tomorrow.
 */
export const fetchJournal = (offset: number): Promise<Journal> => get<Journal>(`/journal?offset=${offset}`)

/**
 * Reports a misspelling.
 *
 * Like a kept line, the id is minted here: a typo spotted on a train is the
 * reader's to withdraw long before the stand hears about it, and a retried
 * delivery has to land once rather than twice.
 */
export function reportTypo(spotted: { piece_id: string; paragraph: number; quoted: string }): Typo {
  const reported: Typo = {
    ...spotted,
    id: mintId(),
    spotted_at: now(),
  }
  void queue({ path: '/typos', method: 'POST', body: { ...spotted, client_id: reported.id, spotted_at: reported.spotted_at } })
  return reported
}

export const withdrawTypo = (id: string): Promise<void> => queue({ path: `/typos/${id}`, method: 'DELETE', body: {} })

export const signIn = (password: string): Promise<Session | null> => send<Session>('/session', 'POST', { password })

export const signOut = (): Promise<Session | null> => send<Session>('/session', 'DELETE')

/** Every device signed in to the stand, newest first. */
export const fetchDevices = (): Promise<{ devices: Device[] }> => get<{ devices: Device[] }>('/sessions')

/**
 * Ends every session, including this one.
 *
 * Not queued like the reading marks are: signing out everywhere is the thing
 * a reader does *because* something is wrong, and an offline queue would
 * promise it had happened while the lost phone was still reading.
 */
export const signOutEverywhere = (): Promise<{ ended: number } | null> =>
  send<{ ended: number }>('/sessions', 'DELETE')

/**
 * Reports where the reader is.
 *
 * Queued like every other change, so a piece read on a train is read when the
 * phone gets home. The call returns before the change is stored: this fires
 * from a scroll handler, and awaiting a database write per paragraph would be
 * felt in the scrolling.
 */
export function report(id: string, moved: { paragraph?: number; read?: boolean }): void {
  void queue({ path: `/progress/${id}`, method: 'POST', body: { ...moved, marked_at: now() } })
}
