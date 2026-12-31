/**
 * The reading view.
 *
 * Everything here serves one line of text at a time: a measure that stays near
 * 60-70 characters, a size that does not need a pinch on a phone, and leading
 * loose enough to read for seven minutes without losing the line. The trailing
 * blocks are set apart from the prose because they are not part of the read.
 */

import { Fragment, useEffect, useMemo, useRef, useState } from 'react'

import { ApiError, fetchPiece, reportTypo, type LibraryIndex, type Piece, type PieceSummary, type Runs } from '@/api'
import { BookmarkBar } from '@/Bookmarks'
import { ReactionBar } from '@/Feedback'
import { ArrowLeftIcon, ArrowRightIcon } from '@/Icons'
import { markRuns } from '@/inline'
import { Empty, minutes, navigate, ReadingMark } from '@/Library'
import { linksFrom, linksTo, type Links } from '@/links'
import { KeepBar, KeptLines, NoteEditor, useSelection } from '@/Marks'
import { pickNext, type Next } from '@/next'
import { go, keepPlace, placeHere, type Place } from '@/routing'
import type { MarksStore } from '@/useMarks'
import type { BookmarkStore } from '@/useBookmarks'
import type { ReactionStore } from '@/useReactions'
import type { ProgressStore } from '@/useProgress'

/**
 * Draws a block of text as the stand sent it: runs that are strong, emphasised
 * or a link, with the kept lines picked out across them.
 *
 * The stand decides what a reader sees (`src/inline.rs`); this only draws it.
 * A link leads somewhere when the piece it names is in the library, and is its
 * caption alone when it is not - a topic that has not been written yet, where
 * a dead link would be worse than none.
 */
function Rich({
  runs,
  marked,
  links,
  states,
}: {
  runs: Runs
  marked?: string[]
  /** Where the links of this piece lead. Without them a link is its caption. */
  links?: Links
  /**
   * The reading state to say beside each link. For a list of pieces, where it
   * helps to choose; in the prose it would be a word the author never wrote.
   */
  states?: ProgressStore['states']
}) {
  return (
    <>
      {markRuns(runs, marked).map((run, index) => {
        let content: React.ReactNode = run.text
        if (run.marked) content = <mark className="bg-accent/20 text-text">{content}</mark>
        if (run.em) content = <em>{content}</em>
        if (run.strong) content = <strong className="font-semibold text-text">{content}</strong>
        const target = run.link ? links?.[run.link] : undefined
        if (target === undefined) return <Fragment key={index}>{content}</Fragment>
        return (
          <Fragment key={index}>
            <a
              href={`/read/${target}`}
              onClick={(event) => {
                navigate(event, { name: 'piece', id: target })
              }}
              className="text-accent underline decoration-accent/40 underline-offset-2"
            >
              {content}
            </a>
            {states ? <Beside state={states.get(target)} /> : null}
          </Fragment>
        )
      })}
    </>
  )
}

/** The reading state after a link, held to it by a space that does not break. */
function Beside({ state }: { state: ReturnType<ProgressStore['states']['get']> }) {
  if (state === undefined) return null
  return (
    <span className="whitespace-nowrap">
      {'\u00a0'}
      <ReadingMark state={state} />
    </span>
  )
}

/** The line under the title of a piece that is not the text that was read. */
export function changedSince(paragraphs: number, of: number): string {
  if (paragraphs === 0) return 'Changed since you read it.'
  if (paragraphs >= of) return 'Rewritten since you read it.'
  return `Changed since you read it: ${paragraphs} of ${of} paragraphs.`
}

/** A trailing block, set apart from the prose it follows. */
function Block({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section aria-label={title} className="flex flex-col gap-3 border-t border-line pt-6">
      <h2 className="font-mono text-xs uppercase tracking-caption text-dim">{title}</h2>
      {children}
    </section>
  )
}

/**
 * A block in a frame of its own, for text that is not a continuation of what
 * precedes it.
 *
 * The reference needs this and the song seed does not: a rule above a heading
 * reads as "next section of the same thing", which is true of the seed after
 * the one-liner and false of a dry factual card after the seed. On the stand
 * the two ran together and the reference read as more song notes.
 */
function Framed({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section aria-label={title} className="flex flex-col gap-3 rounded-xl border border-line bg-raise p-5">
      <h2 className="font-mono text-xs uppercase tracking-caption text-dim">{title}</h2>
      {children}
    </section>
  )
}

/**
 * The reading view for one piece.
 *
 * Keyed by the piece's id from outside, so opening another piece mounts a
 * fresh screen rather than clearing this one's state on the way in: a piece
 * half-replaced by the next one is a frame the reader should never see.
 */
export function ReaderScreen({
  library,
  id,
  progress,
  marks,
  bookmarks,
  reactions,
}: {
  library: LibraryIndex
  id: string
  progress: ProgressStore
  marks: MarksStore
  bookmarks: BookmarkStore
  reactions: ReactionStore
}) {
  const [piece, setPiece] = useState<Piece | null>(null)
  const [error, setError] = useState<string | null>(null)
  const paragraphs = useRef<(HTMLParagraphElement | null)[]>([])
  const restored = useRef(false)

  const state = progress.states.get(id)
  const isRead = state?.status === 'read'

  useEffect(() => {
    let cancelled = false
    void fetchPiece(id)
      .then((loaded) => {
        if (!cancelled) setPiece(loaded)
      })
      .catch((cause: unknown) => {
        if (!cancelled) setError(cause instanceof ApiError ? cause.message : 'The piece could not be opened.')
      })
    return () => {
      cancelled = true
    }
  }, [id])

  // What to offer at the end. Worked out here and not asked of the stand: the
  // index and the reading state are on the device, and the end of a piece is
  // reached most often where there is no stand to ask.
  const { states, known } = progress
  const next = useMemo(
    () => (known ? pickNext(library.pieces, (piece) => states.get(piece)?.status === 'read', id) : null),
    [known, library.pieces, states, id],
  )
  const nextPiece = next?.next ?? null

  const { opened } = progress
  useEffect(() => {
    opened(id)
  }, [id, opened])

  // Where the piece opens, once both the text and the reader's progress are
  // here. Waiting for both matters: the progress arrives on its own request,
  // and restoring on the text alone put every piece back at the top - which is
  // what the first live run of this screen did.
  //
  // Back returns to the very place that was left. Otherwise a piece being read
  // opens where the reader stopped, and a finished one from its top: its
  // position is its last paragraph, and opening there hid whatever is said
  // under the title five screens above - that the text has changed, for one.
  const left = useRef(placeHere())
  const savedAt = isRead ? 0 : (state?.paragraph ?? 0)
  useEffect(() => {
    if (!piece || !known || restored.current) return
    restored.current = true
    // A paragraph flush against the top edge reads as a page that was cut; the
    // header's height back is where a person would have stopped.
    const { paragraph, top } = left.current ?? { paragraph: savedAt, top: 72 }
    const element = paragraphs.current[paragraph]
    if (left.current === null && savedAt <= 0) window.scrollTo(0, 0)
    else if (element) window.scrollBy({ top: element.getBoundingClientRect().top - top })
  }, [piece, known, savedAt])

  // Follow the reader down the page. The reported paragraph is the last one
  // whose top has passed the middle of the screen: that is the line being
  // read, not the one about to appear.
  const { atParagraph } = progress
  useEffect(() => {
    if (!piece) return undefined
    let frame = 0
    let still: number | undefined
    const here = (): Place => {
      const middle = window.innerHeight / 2
      let paragraph = 0
      let top = 0
      paragraphs.current.forEach((element, index) => {
        const edge = element?.getBoundingClientRect().top
        if (edge !== undefined && (index === 0 || edge < middle)) [paragraph, top] = [index, edge]
      })
      return { paragraph, top }
    }
    // Written when the page comes to rest and when it is touched, a link
    // being followed among the touches: Safari refuses more than a hundred
    // writes to the history in half a minute, and a scroll is many more.
    const keep = (): void => {
      keepPlace(here())
    }
    const onScroll = (): void => {
      window.clearTimeout(still)
      still = window.setTimeout(keep, 300)
      if (frame) return
      frame = window.requestAnimationFrame(() => {
        frame = 0
        atParagraph(id, here().paragraph)
      })
    }
    window.addEventListener('scroll', onScroll, { passive: true })
    window.addEventListener('pointerdown', keep)
    return () => {
      window.removeEventListener('scroll', onScroll)
      window.removeEventListener('pointerdown', keep)
      window.clearTimeout(still)
      if (frame) window.cancelAnimationFrame(frame)
    }
  }, [piece, id, atParagraph])

  const [selection, clearSelection] = useSelection(piece !== null)
  const kept = marks.quotesIn(id)
  // The lines kept from this piece, matched back onto the text by their words
  // rather than by an offset: a piece edited in the vault would shift every
  // offset, and a highlight on the wrong sentence is worse than none.
  const highlights = new Map<number, string[]>()
  for (const quote of kept) {
    highlights.set(quote.paragraph, [...(highlights.get(quote.paragraph) ?? []), quote.text])
  }

  const order = library.pieces.map((summary) => summary.id)
  const at = order.indexOf(id)
  const previous = at > 0 ? (library.pieces[at - 1] ?? null) : null

  // On a desktop the arrows are the fastest way through a library; on a phone
  // there is no keyboard and the links below do the same job.
  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.metaKey || event.ctrlKey || event.altKey) return
      if (event.key === 'ArrowLeft' && previous) go({ name: 'piece', id: previous.id })
      if (event.key === 'ArrowRight' && nextPiece) go({ name: 'piece', id: nextPiece.id })
      if (event.key === 't') go({ name: 'library' })
    }
    window.addEventListener('keydown', onKey)
    return () => {
      window.removeEventListener('keydown', onKey)
    }
  }, [previous, nextPiece])

  if (error !== null) {
    return <Empty title={error} />
  }
  if (!piece) {
    // A held frame rather than a spinner: the text arrives in a moment, and a
    // spinner would make a fast load flash.
    return <div className="px-3 py-12 text-sm text-dim">Opening…</div>
  }

  const shelf = library.sections.find((section) => section.id === piece.section)
  const links = linksFrom(library, id)
  const leadingHere = linksTo(library, id)
  const changed = isRead ? state.changed : undefined

  return (
    <article className="flex flex-col gap-8 px-3">
      <header className="flex flex-col gap-3">
        {shelf ? (
          <a
            href={`/section/${shelf.id}`}
            onClick={(event) => {
              if (event.metaKey || event.ctrlKey || event.shiftKey || event.button !== 0) return
              event.preventDefault()
              go({ name: 'section', section: shelf.id })
            }}
            className="font-mono text-xs uppercase tracking-caption text-dim hover:text-accent"
          >
            {shelf.title}
          </a>
        ) : null}
        <h1 className="text-balance text-3xl font-semibold leading-tight tracking-tight text-text sm:text-4xl">
          {piece.title}
        </h1>
        <p className="font-mono text-xs text-dim">
          {minutes(piece.words)} min · {piece.words} words
        </p>
        {changed ? (
          <p className="text-sm text-dim">
            {changedSince(changed.length, piece.paragraphs.length)}
            {changed.length > 0 ? (
              <>
                {' '}
                <button
                  type="button"
                  onClick={() => {
                    paragraphs.current[changed[0] ?? 0]?.scrollIntoView({ block: 'center' })
                  }}
                  className="text-accent underline decoration-accent/40 underline-offset-2"
                >
                  {changed.length === 1 ? 'Show it' : 'Show the first'}
                </button>
              </>
            ) : null}
          </p>
        ) : null}
      </header>

      <div className="relative flex flex-col gap-5">
        {piece.paragraphs.map((paragraph, index) => (
          <p
            key={index}
            data-paragraph={index}
            ref={(element) => {
              paragraphs.current[index] = element
            }}
            className={`text-pretty text-xl leading-[1.75] text-text sm:text-lg sm:leading-[1.8] ${
              changed?.includes(index) ? '-ml-3 border-l-2 border-accent/40 pl-2.5' : ''
            }`}
          >
            <Rich runs={paragraph} marked={highlights.get(index)} links={links} />
          </p>
        ))}
        {selection ? (
          <KeepBar
            selection={selection}
            onKeep={(text, at) => {
              marks.keep({ piece_id: id, paragraph: at, text, comment: null })
              clearSelection()
            }}
            onTypo={(text, at) => {
              reportTypo({ piece_id: id, paragraph: at, quoted: text })
              clearSelection()
            }}
          />
        ) : null}
      </div>

      {piece.neighbours.length > 0 ? (
        <Block title="Neighbours">
          <ul className="flex flex-col gap-2">
            {piece.neighbours.map((neighbour, index) => (
              <li key={index} className="text-lg leading-relaxed text-dim">
                <Rich runs={neighbour} links={links} states={states} />
              </li>
            ))}
          </ul>
        </Block>
      ) : null}

      {leadingHere.length > 0 ? (
        <Block title="Linked from">
          <ul className="flex flex-col gap-2">
            {leadingHere.map((from) => (
              <li key={from.id} className="text-lg leading-relaxed text-dim">
                <a
                  href={`/read/${from.id}`}
                  onClick={(event) => {
                    navigate(event, { name: 'piece', id: from.id })
                  }}
                  className="text-accent underline decoration-accent/40 underline-offset-2"
                >
                  {from.title}
                </a>
                <Beside state={states.get(from.id)} />
              </li>
            ))}
          </ul>
        </Block>
      ) : null}

      {piece.one_liner ? (
        <Block title="In one line">
          <blockquote className="border-l-2 border-accent pl-4 text-lg font-medium leading-snug text-text">
            {piece.one_liner}
          </blockquote>
        </Block>
      ) : null}

      {piece.song.length > 0 ? (
        <Block title="Song seed">
          <ul className="flex flex-col gap-2">
            {piece.song.map((line, index) => (
              <li key={index} className="text-lg leading-relaxed text-dim">
                <Rich runs={line} />
              </li>
            ))}
          </ul>
        </Block>
      ) : null}

      {piece.reference.length > 0 ? (
        <Framed title="What this was">
          <ul className="flex flex-col gap-2">
            {piece.reference.map((line, index) => (
              <li key={index} className="text-lg leading-relaxed text-dim">
                <Rich runs={line} links={links} />
              </li>
            ))}
          </ul>
        </Framed>
      ) : null}

      {kept.length > 0 ? (
        <Block title="Kept lines">
          <KeptLines quotes={kept} marks={marks} />
        </Block>
      ) : null}

      <Block title="How it landed">
        <ReactionBar pieceId={id} reactions={reactions} />
      </Block>

      <Block title="Keep this one">
        <BookmarkBar pieceId={id} bookmarks={bookmarks} />
      </Block>

      <Block title="Note">
        <NoteEditor pieceId={id} marks={marks} />
      </Block>

      <Finish
        library={library}
        piece={piece}
        isRead={isRead}
        changed={changed !== undefined}
        next={next}
        previous={previous}
        progress={progress}
      />
    </article>
  )
}

/**
 * The end of a piece: whether it is finished, and what comes next.
 *
 * Finishing is a button rather than something that happens on reaching the
 * bottom: scrolling past the song seed to see how long a piece is should not
 * silently mark it read, and a reader who abandons one halfway has not
 * finished it either. A piece that has changed since is finished anew by the
 * same button, which is what takes the mark off it: opening it is not having
 * read it.
 */
function Finish({
  library,
  piece,
  isRead,
  changed,
  next,
  previous,
  progress,
}: {
  library: LibraryIndex
  piece: Piece
  isRead: boolean
  /** Whether the text is no longer the one that was read. */
  changed: boolean
  /** What to offer; `null` until it is known what has been read. */
  next: Next<PieceSummary> | null
  previous: PieceSummary | null
  progress: ProgressStore
}) {
  const offer = next?.next ?? null
  const stay = next?.onShelf && next.onShelf.id !== offer?.id ? next.onShelf : null
  const done = isRead && !changed
  const shelf = library.sections.find((section) => section.id === offer?.section)
  return (
    <div className="flex flex-col gap-6 border-t border-line pt-6 pb-4">
      <button
        type="button"
        onClick={() => {
          progress.setRead(piece.id, !done, piece.rev)
        }}
        className={`self-start rounded-lg px-4 py-2 text-sm font-medium transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent ${
          done ? 'bg-soft text-dim hover:text-text' : 'bg-accent text-on-accent hover:opacity-90'
        }`}
      >
        {done ? 'Read · mark unread' : changed ? 'Mark the new text read' : 'Mark as read'}
      </button>

      {offer ? (
        <a
          href={`/read/${offer.id}`}
          onClick={(event) => {
            navigate(event, { name: 'piece', id: offer.id })
          }}
          className="flex flex-col gap-2 rounded-xl border border-line p-4 transition-colors hover:border-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
        >
          <span className="font-mono text-xs uppercase tracking-caption text-dim">Next, unread</span>
          <span className="text-lg font-medium leading-snug text-text">{offer.title}</span>
          {offer.one_liner ? <span className="text-sm leading-snug text-dim">{offer.one_liner}</span> : null}
          <span className="font-mono text-xs text-dim">
            {minutes(offer.words)} min{shelf ? ` · ${shelf.title}` : ''}
          </span>
        </a>
      ) : next !== null ? (
        <p className="text-sm text-dim">{isRead ? 'That was the last unread piece.' : 'This is the last unread piece.'}</p>
      ) : null}

      {stay ? (
        <a
          href={`/read/${stay.id}`}
          onClick={(event) => {
            navigate(event, { name: 'piece', id: stay.id })
          }}
          className="flex items-center gap-2 self-start rounded-lg px-3 py-2 text-sm text-dim transition-colors hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
        >
          <ArrowRightIcon size={16} className="shrink-0" />
          On this shelf: {stay.title}
        </a>
      ) : null}

      {previous ? (
        <a
          href={`/read/${previous.id}`}
          onClick={(event) => {
            if (event.metaKey || event.ctrlKey || event.shiftKey || event.button !== 0) return
            event.preventDefault()
            go({ name: 'piece', id: previous.id })
          }}
          className="flex items-center gap-2 self-start rounded-lg px-3 py-2 text-sm text-dim transition-colors hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
        >
          <ArrowLeftIcon size={16} />
          {previous.title}
        </a>
      ) : null}
    </div>
  )
}
