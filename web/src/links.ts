/**
 * Where a piece leads, and what leads to it.
 *
 * The stand works the links out (`Library::join` in `src/library.rs`) and
 * sends them with the index: the path as the text has it, and the id it names.
 * The text keeps the path, so a piece published later turns an old caption
 * into a link as soon as the index is fetched, without the text being fetched
 * again. A path that is not here names a piece not written yet, and its
 * caption is the answer.
 */

import type { LibraryIndex, PieceSummary } from '@/api'

/** The links of one piece: the path in its text, and the id it leads to. */
export type Links = Readonly<Record<string, string>>

const NONE: Links = {}

/** Where the links in a piece's text lead. */
export function linksFrom(library: LibraryIndex, id: string): Links {
  return library.pieces.find((piece) => piece.id === id)?.links ?? NONE
}

/**
 * The pieces that lead here and are not led to from here, in reading order.
 *
 * Two neighbours usually name each other, and a list repeating the one above
 * it would say nothing. What is left is what the piece's own author could not
 * have known: whatever was written after it.
 */
export function linksTo(library: LibraryIndex, id: string): PieceSummary[] {
  const own = new Set(Object.values(linksFrom(library, id)))
  return library.pieces.filter(
    (piece) => piece.id !== id && !own.has(piece.id) && Object.values(piece.links ?? NONE).includes(id),
  )
}
