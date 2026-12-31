/**
 * What to read next, as one rule.
 *
 * The stand keeps the same rule in `src/next.rs` and answers `GET /api/next`
 * with it. The app does not ask: the index and the reading state are on the
 * device, and the end of a piece is reached most often where there is no stand
 * to ask - on a train it used to say so, and offer nothing, in a library with
 * dozens unread. `tests/shared/next.json` holds the cases both are run
 * against, so the two cannot come to disagree quietly.
 */

/** A piece, as far as the rule cares. */
interface Shelved {
  id: string
  section: string
}

/** What a reader is offered at the end of a piece. */
export interface Next<T> {
  /** An unread piece from the next shelf that has one, or from this one when no other has. */
  next: T | null
  /** The next unread piece on the shelf just read, for a reader who wants to stay. */
  onShelf: T | null
}

/**
 * Picks from the pieces in reading order.
 *
 * Another shelf first, and the shelves are walked on from the one just read
 * and round again, so a reader who follows the offer passes through all of
 * them. The piece just read is never the answer: it is the one on the screen.
 */
export function pickNext<T extends Shelved>(order: readonly T[], isRead: (id: string) => boolean, after: string | null): Next<T> {
  const here = after === null ? -1 : order.findIndex((piece) => piece.id === after)
  const current = order[here]
  if (current === undefined) return { next: order.find((piece) => !isRead(piece.id)) ?? null, onShelf: null }

  // From the piece just read onwards, then from the top.
  const ahead = [...order.slice(here + 1), ...order.slice(0, here)].filter((piece) => !isRead(piece.id))
  const onShelf = ahead.find((piece) => piece.section === current.section) ?? null
  return { next: ahead.find((piece) => piece.section !== current.section) ?? onShelf, onShelf }
}
