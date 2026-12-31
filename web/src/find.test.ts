import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

import type { Note, Quote, Topic } from '@/api'
import { find, shelve, type Found } from '@/find'
import { stem } from '@/stems'

interface Shared {
  stems: Record<string, string>
  library: { id: string; title: string; paragraphs: string[]; one_liner?: string; song?: string[]; reference?: string[] }[]
  notes: Note[]
  quotes: Quote[]
  plan: Topic[]
  cases: { name: string; query: string; words: string[]; pieces?: object[]; yours?: object[]; topics?: string[] }[]
}

// The cases the stand's own search is run against (`src/search.rs`): a word
// looked for on a train has to be found where it was found at home.
const SHARED = JSON.parse(readFileSync(fileURLToPath(new URL('../../tests/shared/search.json', import.meta.url)), 'utf8')) as Shared

const runs = (blocks: string[] = []): { text: string }[][] => blocks.map((text) => [{ text }])

const shelved = (
  pieces: { id: string; title?: string; paragraphs: string[]; one_liner?: string; song?: string[]; reference?: string[] }[],
): ReturnType<typeof shelve> =>
  shelve(
    pieces.map((piece) => ({
      id: piece.id,
      title: piece.title ?? 'Untitled',
      paragraphs: runs(piece.paragraphs),
      one_liner: piece.one_liner ?? null,
      song: runs(piece.song),
      reference: runs(piece.reference),
    })),
  )

const NOTHING = { notes: [], quotes: [], plan: { shelves: [] } }

/** Runs with the words found in square brackets, as the cases write them. */
const bracketed = (found: Found[]): string => found.map(({ text, hit }) => (hit === true ? `[${text}]` : text)).join('')

describe('find', () => {
  const shelves = shelved(SHARED.library)
  const beside = {
    notes: SHARED.notes,
    quotes: SHARED.quotes,
    plan: { shelves: SHARED.plan.map((topic) => ({ id: topic.section, title: topic.section, topics: [topic] })) },
  }

  it('reads the shared cases', () => {
    expect(SHARED.cases.length).toBeGreaterThanOrEqual(20)
  })

  it.each(Object.entries(SHARED.stems))('takes %s for a form of %s', (word, expected) => {
    expect(stem(word)).toBe(expected)
  })

  it.each(SHARED.cases)('$name', ({ query, words, pieces = [], yours = [], topics = [] }) => {
    const answer = find(shelves, beside, query, stem)
    expect(answer.words).toEqual(words)
    expect(answer.pieces.map((piece) => ({ ...piece, title: bracketed(piece.title), excerpt: bracketed(piece.excerpt) }))).toEqual(pieces)
    expect(
      answer.yours.map(({ kind, id, piece, excerpt, comment }) => ({
        kind,
        id: id ?? null,
        piece,
        excerpt: bracketed(excerpt),
        comment: comment === undefined ? null : bracketed(comment),
      })),
    ).toEqual(yours)
    expect(answer.topics.map((topic) => bracketed(topic.title))).toEqual(topics)
  })

  it('puts the title first, then words that meet, then the most places', () => {
    const order = find(
      shelved([
        { id: 'scattered', paragraphs: ['Salt.', 'Road.', 'Salt.', 'Road.'] },
        { id: 'meets-once', paragraphs: ['Salt on the road.'] },
        { id: 'meets-twice', paragraphs: ['Salt, road.', 'Road, salt.'] },
        { id: 'lacks-one', paragraphs: ['Salt, salt and salt.'] },
        { id: 'titled', title: 'Salt', paragraphs: ['A road.'] },
      ]),
      NOTHING,
      'road salt ',
      stem,
    ).pieces.map((piece) => `${piece.id} ${String(piece.places)}`)
    expect(order).toEqual(['titled 1', 'meets-twice 2', 'meets-once 1', 'scattered 4'])
  })

  it('cuts a long answer and says how long it was', () => {
    const answer = find(shelved(Array.from({ length: 57 }, (_, at) => ({ id: String(at), paragraphs: ['Salt.'] }))), NOTHING, 'salt', stem)
    expect(answer.pieces).toHaveLength(50)
    expect(answer.found.pieces).toBe(57)
    expect(answer.pieces[0]?.id).toBe('0')
  })

  it('never shows more than an excerpt, and always the word', () => {
    const wall = 'x'.repeat(400)
    const lamps = '🪔'.repeat(200)
    for (const text of [`salt${wall}`, `${wall} salt`, `salt ${wall}`, `${lamps} salt ${lamps}`, `${'word '.repeat(80)}salt ${'word '.repeat(80)}`]) {
      const [found] = find(shelved([{ id: 'a', paragraphs: [text] }]), NOTHING, 'salt', stem).pieces
      const length = [...(found?.excerpt ?? []).map((run) => run.text).join('')].length
      expect(length).toBeLessThanOrEqual(162)
      expect(found?.excerpt.some((run) => run.hit)).toBe(true)
      // A character is never cut in half.
      expect(found?.excerpt.some((run) => /[\ud800-\udbff](?![\udc00-\udfff])/.test(run.text))).toBe(false)
    }
  })
})
