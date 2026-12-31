import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

import { pickNext } from '@/next'

interface Case {
  name: string
  pieces: string[]
  read: string[]
  after: string | null
  next: string | null
  on_shelf: string | null
}

// The cases the stand's own rule is run against (`src/next.rs`): the app and
// the stand answer the same question, and this is what keeps the answers one.
const CASES = JSON.parse(
  readFileSync(fileURLToPath(new URL('../../tests/shared/next.json', import.meta.url)), 'utf8'),
) as Case[]

describe('pickNext', () => {
  it('reads the shared cases', () => {
    expect(CASES.length).toBeGreaterThanOrEqual(8)
  })

  it.each(CASES)('$name', ({ pieces, read, after, next, on_shelf }) => {
    const order = pieces.map((id) => ({ id, section: id.split('/')[0] ?? '' }))
    const picked = pickNext(order, (id) => read.includes(id), after)
    expect(picked.next?.id ?? null).toBe(next)
    expect(picked.onShelf?.id ?? null).toBe(on_shelf)
  })
})
