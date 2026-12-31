import { describe, expect, it } from 'vitest'

import type { LibraryIndex, PieceSummary } from '@/api'
import { linksFrom, linksTo } from '@/links'

const piece = (id: string, links?: Record<string, string>): PieceSummary => ({
  id,
  section: id.split('/')[0] ?? '',
  title: id,
  written: null,
  words: 1000,
  one_liner: null,
  links,
})

/** `a` names `b` and `c`; `b` names `a` back; `d` names `a` and itself. */
const library: LibraryIndex = {
  sections: [],
  pieces: [
    piece('x/a', { 'Library/x/B': 'x/b', 'Library/x/C': 'x/c' }),
    piece('x/b', { 'Library/x/A': 'x/a' }),
    piece('x/c'),
    piece('y/d', { 'Library/x/A': 'x/a', 'Library/x/A#Part': 'x/a', 'Library/y/D': 'y/d' }),
  ],
}

const ids = (pieces: PieceSummary[]): string[] => pieces.map((found) => found.id)

describe('links', () => {
  it('knows where the paths of a text lead', () => {
    expect(linksFrom(library, 'x/a')['Library/x/B']).toBe('x/b')
    // A topic not written yet has no entry, and its caption stays a caption.
    expect(linksFrom(library, 'x/a')['Library/x/Unwritten']).toBeUndefined()
  })

  it('has nothing to say about a piece without links, or not in the index', () => {
    expect(linksFrom(library, 'x/c')).toEqual({})
    expect(linksFrom(library, 'z/none')).toEqual({})
  })

  it('names what leads here, once, and leaves out what this piece names itself', () => {
    // `b` is among the neighbours already; `d` came later and is news.
    expect(ids(linksTo(library, 'x/a'))).toEqual(['y/d'])
    expect(ids(linksTo(library, 'x/c'))).toEqual(['x/a'])
  })

  it('does not say a piece leads to itself', () => {
    expect(linksTo(library, 'y/d')).toEqual([])
  })
})
