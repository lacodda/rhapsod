/**
 * Finding a piece, or something the reader wrote, by the words in it.
 *
 * The stand keeps the same rules in `src/search.rs` and answers
 * `GET /api/search` with them. The app follows them itself over the pieces it
 * holds, because half the looking-for happens where the stand is out of reach.
 * `tests/shared/search.json` holds the cases both are run against (ADR 0009).
 *
 * How the forms of a word are told is handed in (see `stems.ts`): that part is
 * WebAssembly, and nobody waits for it who is not searching.
 */

import type { Note, Piece, Plan, Quote } from '@/api'
import { visibleText } from '@/inline'

/** What the forms of a word have in common. */
export type Stem = (word: string) => string

/** A stretch of text, and whether it is one of the words looked for. */
export interface Found {
  text: string
  hit?: true
}

/** The part of a piece a word stands in, in the order the screen shows them. */
export type Part = 'title' | 'text' | 'one_liner' | 'song' | 'reference'

export interface FoundPiece {
  id: string
  title: Found[]
  /** How many paragraphs the words stand in; zero when only the title has them. */
  places: number
  /** Where the excerpt is from. */
  part: Part
  /** The paragraph it is from; `null` when the words are not in the prose. */
  paragraph: number | null
  /** What stands there, cut to size. */
  excerpt: Found[]
}

/** A note, or a kept line with what was said about it. */
export interface FoundWords {
  kind: 'note' | 'quote'
  id?: string
  /** The piece it belongs to, which the library may no longer hold. */
  piece: string
  paragraph?: number
  excerpt: Found[]
  comment?: Found[]
  at: string
}

export interface FoundTopic {
  id: string
  title: Found[]
  section: string
}

/** What a search answers, here and on the stand alike. */
export interface Answer {
  /** The words that were looked for, once those that say nothing are out. */
  words: string[]
  pieces: FoundPiece[]
  yours: FoundWords[]
  topics: FoundTopic[]
  /** How many there are of each, shown or not. */
  found: { pieces: number; yours: number; topics: number }
  /** What was looked through: what an empty answer is worth. */
  searched: { pieces: number; notes: number; quotes: number }
}

/** How many of each kind an answer carries. */
const SHOWN = 50

/** How many words of a query are looked for. */
const ASKED = 12

/** How much of a paragraph an excerpt shows, in characters. */
const EXCERPT = 160

/** How far before the first word found an excerpt may begin, in characters. */
const LEAD = 60

/** Words that say nothing about what is looked for once another word is there. */
const COMMON = new Set(
  'the and for with from that this was were are что кто где как это или для над под при без про'.split(' '),
)

/** One word looked for. */
interface Term {
  word: string
  stem: string
  /** Whether it may be the beginning of a longer word, still being typed. */
  open: boolean
}

/** A word of a text: where it stands, and what it is compared as. */
interface Word {
  start: number
  end: number
  word: string
}

interface Block {
  part: Part
  at: number
  text: string
  words: Word[]
}

/** The pieces a device holds, read once and searched as often as a letter is typed. */
export type Shelves = { id: string; blocks: Block[] }[]

/** What the reader wrote, and what could still be written. */
export interface Beside {
  notes: readonly Note[]
  quotes: readonly Quote[]
  plan: Plan
}

/** Reads every word of the pieces, given in reading order. */
export function shelve(pieces: readonly Pick<Piece, 'id' | 'title' | 'paragraphs' | 'one_liner' | 'song' | 'reference'>[]): Shelves {
  return pieces.map((piece) => {
    const block = (part: Part, at: number, written: string): Block => {
      const text = collapse(written)
      return { part, at, text, words: words(text) }
    }
    return {
      id: piece.id,
      // The neighbours are left out: they name other pieces, and every piece
      // beside the one looked for would be found with it.
      blocks: [
        block('title', 0, piece.title),
        ...piece.paragraphs.map((runs, at) => block('text', at, visibleText(runs))),
        ...(piece.one_liner === null ? [] : [block('one_liner', 0, piece.one_liner)]),
        ...piece.song.map((runs, at) => block('song', at, visibleText(runs))),
        ...piece.reference.map((runs, at) => block('reference', at, visibleText(runs))),
      ],
    }
  })
}

/**
 * Looks for the words of a query.
 *
 * Everything found holds every word looked for, in any of its forms.
 */
export function find(shelves: Shelves, beside: Beside, query: string, stem: Stem): Answer {
  const asked = terms(query, stem)
  const searched = { pieces: shelves.length, notes: beside.notes.length, quotes: beside.quotes.length }
  if (asked.length === 0) {
    return { words: [], pieces: [], yours: [], topics: [], found: { pieces: 0, yours: 0, topics: 0 }, searched }
  }

  const topics = beside.plan.shelves.flatMap((shelf) => shelf.topics)
  // A word that stands somewhere as it was typed is that word. Taking it for a
  // beginning as well would find every "which" for a "whi" that is a name.
  const open = asked.filter((term) => term.open)
  if (open.length > 0) {
    const written = [
      ...beside.notes.map((note) => note.body),
      ...beside.quotes.flatMap((quote) => [quote.text, quote.comment ?? '']),
      ...topics.map((topic) => topic.title),
    ].map(words)
    const all = [...shelves.flatMap((piece) => piece.blocks.map((block) => block.words)), ...written]
    for (const term of open) {
      const whole = { ...term, open: false }
      term.open = !all.some((block) => block.some((word) => takes(whole, word.word, stem)))
    }
  }

  const pieces = inPieces(shelves, asked, stem)
  const yours = inWords(beside, asked, stem)
  const every = (1 << asked.length) - 1
  const wanted = topics.filter((topic) => held(words(topic.title), asked, stem) === every)
  return {
    words: asked.map((term) => term.word),
    pieces: pieces.slice(0, SHOWN).map((standing) => shown(standing, asked, stem)),
    yours: yours.slice(0, SHOWN),
    topics: wanted
      .slice(0, SHOWN)
      .map((topic) => ({ id: topic.id, title: marked(topic.title, words(topic.title), asked, stem), section: topic.section })),
    found: { pieces: pieces.length, yours: yours.length, topics: wanted.length },
    searched,
  }
}

/**
 * The words of a query worth looking for.
 *
 * A word of one or two letters is left out while there is a longer one, and so
 * is a word that stands in every other sentence. A query of nothing else is
 * taken as it is.
 */
function terms(query: string, stem: Stem): Term[] {
  const all = words(query)
  // A space after the last word says it is finished.
  const last = all.at(-1)
  const typing = last !== undefined && last.end === query.length ? last : null

  const telling = ({ word }: Word): boolean => (lengthOf(word) > 2 || /\p{N}/u.test(word)) && !COMMON.has(word)
  const some = all.some(telling)

  const asked: Term[] = []
  for (const each of all) {
    if (some && !telling(each)) continue
    const open = each === typing && lengthOf(each.word) > 2
    const root = stem(each.word)
    const known = asked.find((term) => term.stem === root)
    if (known !== undefined) known.open ||= open
    else if (asked.length < ASKED) asked.push({ word: each.word, stem: root, open })
  }
  return asked
}

/** How the words stand in one piece. */
interface Standing {
  piece: Shelves[number]
  /** How many of the words the title has. */
  inTitle: number
  /** Whether they all meet in one paragraph. */
  meet: boolean
  places: number
  /** The block to show, unless the title alone has them. */
  best: Block | null
}

/**
 * The pieces that hold every word: those that have more of them in the title
 * first, then those that have them all in one paragraph, then those that have
 * them in more places; reading order decides the rest.
 */
function inPieces(shelves: Shelves, asked: Term[], stem: Stem): Standing[] {
  const every = (1 << asked.length) - 1
  const found: Standing[] = []
  for (const piece of shelves) {
    const holding = piece.blocks.map((block) => ({ block, held: held(block.words, asked, stem) }))
    if (holding.reduce((all, one) => all | one.held, 0) !== every) continue
    const below = holding.filter(({ block, held }) => block.part !== 'title' && held !== 0)
    // A place is a paragraph where all the words meet; when they meet in none,
    // one that has any of them.
    const meet = below.some((one) => one.held === every)
    const most = Math.max(0, ...below.map((one) => bits(one.held)))
    found.push({
      piece,
      inTitle: bits(holding.find(({ block }) => block.part === 'title')?.held ?? 0),
      meet,
      places: below.filter((one) => !meet || one.held === every).length,
      best: below.find((one) => bits(one.held) === most)?.block ?? null,
    })
  }
  // Stable, so pieces that are alike stay in reading order.
  return found.sort((a, b) => b.inTitle - a.inTitle || Number(b.meet) - Number(a.meet) || b.places - a.places)
}

function shown({ piece, places, best }: Standing, asked: Term[], stem: Stem): FoundPiece {
  const title = piece.blocks.find((block) => block.part === 'title')
  // Nothing under the title has the words; the line to remember says what the
  // piece is.
  const from = best ?? piece.blocks.find((block) => block.part === 'one_liner')
  return {
    id: piece.id,
    title: title === undefined ? [] : marked(title.text, title.words, asked, stem),
    places,
    part: best?.part ?? 'title',
    paragraph: best?.part === 'text' ? best.at : null,
    excerpt: from === undefined ? [] : excerpt(from.text, from.words, asked, stem),
  }
}

/** The notes and kept lines that hold every word, the newest first. */
function inWords({ notes, quotes }: Beside, asked: Term[], stem: Stem): FoundWords[] {
  const every = (1 << asked.length) - 1
  const read = (written: string): { text: string; words: Word[]; held: number } => {
    const text = collapse(written)
    const all = words(text)
    return { text, words: all, held: held(all, asked, stem) }
  }
  const found: FoundWords[] = []
  for (const note of notes) {
    const body = read(note.body)
    if (body.held !== every) continue
    found.push({ kind: 'note', piece: note.piece_id, excerpt: excerpt(body.text, body.words, asked, stem), at: note.updated_at })
  }
  for (const quote of quotes) {
    const text = read(quote.text)
    const comment = quote.comment === null ? null : read(quote.comment)
    if ((text.held | (comment?.held ?? 0)) !== every) continue
    found.push({
      kind: 'quote',
      id: quote.id,
      piece: quote.piece_id,
      paragraph: quote.paragraph,
      excerpt: excerpt(text.text, text.words, asked, stem),
      ...(comment === null ? {} : { comment: excerpt(comment.text, comment.words, asked, stem) }),
      at: quote.created_at,
    })
  }
  return found.sort((a, b) => (a.at < b.at ? 1 : a.at > b.at ? -1 : 0))
}

function takes(term: Term, word: string, stem: Stem): boolean {
  // No stemmer touches the first letter of a word, and working out a stem is
  // what a search spends its time on.
  return (word[0] === term.stem[0] && stem(word) === term.stem) || (term.open && word.startsWith(term.word))
}

/** Which of the words one word is, one bit for each. */
const taken = (word: string, asked: Term[], stem: Stem): number =>
  asked.reduce((all, term, bit) => (takes(term, word, stem) ? all | (1 << bit) : all), 0)

/** Which of the words a text holds. */
const held = (all: Word[], asked: Term[], stem: Stem): number => all.reduce((held, { word }) => held | taken(word, asked, stem), 0)

const bits = (held: number): number => held.toString(2).replaceAll('0', '').length

/** A text as runs, whole. */
const marked = (text: string, all: Word[], asked: Term[], stem: Stem): Found[] =>
  cut(text, 0, text.length, all.filter(({ word }) => taken(word, asked, stem) !== 0))

function cut(text: string, start: number, end: number, hits: Word[]): Found[] {
  const runs: Found[] = []
  let from = start
  for (const hit of hits) {
    if (hit.start >= end || hit.end <= start) continue
    // A word longer than the excerpt is cut with it.
    const [first, last] = [Math.max(hit.start, start), Math.min(hit.end, end)]
    if (first > from) runs.push({ text: text.slice(from, first) })
    runs.push({ text: text.slice(first, last), hit: true })
    from = last
  }
  if (end > from) runs.push({ text: text.slice(from, end) })
  return runs
}

/**
 * The part of a text that shows the words, cut to size.
 *
 * It begins with the sentence they are in when that is near, and otherwise
 * with a word a little before them; `…` stands where a sentence was cut.
 */
function excerpt(text: string, all: Word[], asked: Term[], stem: Stem): Found[] {
  const hits = all.map((word) => ({ ...word, taken: taken(word.word, asked, stem) })).filter((word) => word.taken !== 0)
  // Where each character begins, and where the last one ends: lengths are
  // counted in characters, and an emoji is two of what a string is made of.
  const chars = [...text]
  if (chars.length <= EXCERPT) return cut(text, 0, text.length, hits)
  const at = [0]
  for (const ch of chars) at.push((at.at(-1) ?? 0) + ch.length)
  const place = new Map(at.map((offset, index) => [offset, index]))
  const placeOf = (offset: number): number => place.get(offset) ?? 0

  // The stretch that shows the most of the words, the earliest of equals.
  let anchor = 0
  let most = 0
  hits.forEach((hit, first) => {
    const start = placeOf(hit.start)
    let seen = 0
    for (const next of hits.slice(first)) {
      if (placeOf(next.end) > start + EXCERPT - LEAD) break
      seen |= next.taken
    }
    if (bits(seen) > most) {
      most = bits(seen)
      anchor = start
    }
  })

  let start = 0
  if (anchor > LEAD) {
    const near = Array.from({ length: LEAD + 1 }, (_, back) => anchor - back)
    start =
      near.find((index) => beginsSentence(chars, index)) ??
      near.slice(0, LEAD - LEAD / 3 + 1).findLast((index) => beginsWord(chars, index)) ??
      anchor
  }
  let end = Math.min(start + EXCERPT, chars.length)
  if (end < chars.length) {
    // Back to the end of a word, past the mark that stood after it.
    while (end > anchor && !((isSpace(chars[end]) && IN_WORD.test(chars[end - 1] ?? '')) || endsSentence(chars, end))) end -= 1
    // One word longer than the excerpt: cut where the size says.
    if (end <= anchor) end = Math.min(start + EXCERPT, chars.length)
  }

  const runs = cut(text, at[start] ?? 0, at[end] ?? text.length, hits)
  if (start > 0 && !beginsSentence(chars, start)) {
    if (runs[0]?.hit === undefined && runs[0] !== undefined) runs[0].text = `…${runs[0].text}`
    else runs.unshift({ text: '…' })
  }
  if (end < chars.length && !endsSentence(chars, end)) {
    const last = runs.at(-1)
    if (last?.hit === undefined && last !== undefined) last.text += '…'
    else runs.push({ text: '…' })
  }
  return runs
}

const isSpace = (ch: string | undefined): boolean => ch !== undefined && /\s/u.test(ch)

const beginsWord = (chars: string[], at: number): boolean => at > 0 && isSpace(chars[at - 1]) && chars[at] !== undefined && !isSpace(chars[at])

/** Whether a sentence begins here: after a space that follows its end. */
const beginsSentence = (chars: string[], at: number): boolean => beginsWord(chars, at) && endsSentence(chars, at - 1)

/** Whether a sentence ends just before here, closing quotes and brackets included. */
function endsSentence(chars: string[], at: number): boolean {
  const next = chars[at]
  if (next !== undefined && !isSpace(next)) return false
  let last = at - 1
  while (last >= 0 && '»"”’)'.includes(chars[last] ?? ' ')) last -= 1
  return last >= 0 && '.!?…'.includes(chars[last] ?? ' ')
}

/** A letter, a digit, or an accent written as a character of its own. */
const IN_WORD = /[\p{Alphabetic}\p{N}\u0300-\u036f]/u
const WORDS = /[\p{Alphabetic}\p{N}\u0300-\u036f]+/gu

/**
 * The words of a text.
 *
 * A hyphen and an apostrophe end a word: "Jeanne d'Arc" is found by "arc", and
 * the letter left over is too short to be looked for.
 */
const words = (text: string): Word[] =>
  Array.from(text.matchAll(WORDS), (match) => ({ start: match.index, end: match.index + match[0].length, word: normal(match[0]) }))

/**
 * A word as it is compared: lower case, `ё` as `е`, and without the stress
 * marks an encyclopedia puts over a vowel - nobody types either when looking.
 */
const normal = (word: string): string =>
  Array.from(word.replace(/[\u0300\u0301]/gu, ''), (ch) => ch.toLowerCase())
    .join('')
    .replaceAll('ё', 'е')

const lengthOf = (word: string): number => [...word].length

const collapse = (text: string): string => text.split(/\s+/u).filter(Boolean).join(' ')
