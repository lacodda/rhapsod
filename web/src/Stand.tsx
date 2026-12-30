/**
 * The stand, from where the reader is standing.
 *
 * The screen opens with the one question worth asking before leaving the
 * house - whether the library will be there on the train - and answers it
 * yes or no with the reason. Everything under it is the evidence: which
 * version this is, how much of the library the device holds, whether
 * anything the reader did is still waiting to be delivered.
 *
 * The answer is computed rather than left to the reader to assemble. Facts
 * spread across four groups are a puzzle; a reader standing in a doorway
 * wants the conclusion (see `readiness.ts`).
 */

import { useCallback, useEffect, useRef, useState } from 'react'

import {
  fetchDevices,
  fetchHealth,
  fetchLibrary,
  signOut,
  signOutEverywhere,
  type Device,
  type Health,
  type LibraryIndex,
  type Section,
  type Session,
} from '@/api'
import {
  arrival,
  cacheLibrary,
  fillStatus,
  forgetHeld,
  held,
  installed,
  lastFill,
  paths,
  refreshLibrary,
  secure,
  shortfall,
  watchFills,
  type Filled,
  type Held,
  type Shortfall,
} from '@/offline'
import { CheckIcon, CrossIcon, PendingIcon } from '@/Icons'
import { readiness, verdict, type Check, type Readiness } from '@/readiness'
import { install, offerable, standalone, watchOffer } from '@/install'
import { choose, chosen, holds, wanted, type Chosen } from '@/packages'
import { keep, persisted } from '@/storage'
import { ago, since, size } from '@/units'
import { drain, type SyncState } from '@/sync'

/**
 * How many of the pieces the road needs are on the device.
 *
 * Not `held.pieces`: that counts everything in the cache, including shelves
 * the reader stopped keeping and pieces withdrawn from the library. Counting
 * the wanted ones is what makes "ready" mean ready.
 */
function countHeld(kept: Held, index: LibraryIndex, shelves: Chosen): number {
  return wanted(index.pieces, shelves).filter((piece) => kept.ids.has(piece.id)).length
}

/**
 * How long a refresh is watched for when there is no worker to say whether it
 * is still running. With one, the watch ends on the worker's word and not on
 * a clock: the clock let a second refresh start over a first that was still
 * working its way through the library.
 */
const REFRESH_WATCH_MS = 45_000
const REFRESH_POLL_MS = 1_500

/**
 * How often the screen re-counts while the first fill is still running.
 *
 * Slower than a refresh the reader asked for and is watching: this one runs
 * unasked, and reading the cache is not free.
 */
const FILL_POLL_MS = 2_500

export function StandScreen({
  library,
  sync,
  session,
}: {
  library: LibraryIndex
  sync: SyncState
  session: Session | null
}) {
  // `undefined` is "not asked yet"; `null` is "asked, and the stand is away".
  const [health, setHealth] = useState<Health | null | undefined>(undefined)
  const [holding, setHolding] = useState<Held | null | undefined>(undefined)
  const [usage, setUsage] = useState<number | null>(null)
  /** The index the counts are taken against - refreshed one after a refresh. */
  const [index, setIndex] = useState(library)
  const [refresh, setRefresh] = useState<'idle' | 'running' | 'no-worker' | 'unreachable' | 'short'>('idle')
  /** How the last refresh fell short, when it did. */
  const [short, setShort] = useState<Shortfall | null>(null)
  /**
   * Whether the browser promised to keep what this device holds; `null` where
   * it cannot say, `undefined` until asked.
   */
  const [kept, setKept] = useState<boolean | null | undefined>(undefined)
  /** Whether the offline part of the app is installed; `undefined` until asked. */
  const [worker, setWorker] = useState<boolean | null | undefined>(undefined)
  /** The shelves this device keeps. `null` is all of them (see `packages.ts`). */
  const [keeping, setKeeping] = useState<Chosen>(() => chosen())
  /** Whether the browser has an install offer waiting to be raised. */
  const [offer, setOffer] = useState(() => offerable())
  /**
   * Whether the worker is filling the library; `null` until it has said, and
   * where it cannot - which counts as fetching (see `arrival`).
   */
  const [busy, setBusy] = useState<boolean | null>(null)
  /** How the last fill ended, as the worker reported it. */
  const [filled, setFilled] = useState<Filled | null>(() => lastFill())
  const mounted = useRef(true)

  /** How many pieces the road needs: the whole library, or the chosen shelves. */
  const want = wanted(index.pieces, keeping).length

  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])

  /** Asks the worker where its fills stand, and shows the answer. */
  const askWorker = useCallback(async (): Promise<void> => {
    const status = await fillStatus()
    if (!mounted.current) return
    setBusy(status?.busy ?? null)
    if (status?.last) setFilled(status.last)
  }, [])

  // Every report, for as long as the screen is open: the fill the app makes
  // at start, a widened shelf, a refresh. Each ends with a count worth taking
  // again and a reason worth showing.
  useEffect(
    () =>
      watchFills((report) => {
        setFilled(report)
        void held().then((now) => {
          if (mounted.current) setHolding(now)
        })
        void askWorker()
      }),
    [askWorker],
  )

  // The browser may make its offer after this screen is open, and it is
  // spent the moment it is used.
  useEffect(
    () =>
      watchOffer(() => {
        setOffer(offerable())
      }),
    [],
  )

  /**
   * Fetches the chosen shelves again and drops everything else.
   *
   * This is also how a narrowed selection is applied: the fill that runs on
   * its own only adds, so shelves the reader stopped keeping leave the device
   * here - when they ask, and not behind their back.
   */
  const refreshCache = async (shelves: Chosen): Promise<void> => {
    setRefresh('running')
    setShort(null)
    let fresh: LibraryIndex
    try {
      // From the stand and nowhere else. Away from home the worker answers
      // the index from its copy, and a refresh against the copy fetched
      // nothing, waited, and then looked exactly like one that had worked.
      fresh = await fetchLibrary({ fresh: true })
    } catch {
      if (mounted.current) setRefresh('unreachable')
      return
    }
    // The worker says when it is done and what it did not get. Held in an
    // object because it is written from the listener, between the awaits.
    const report: { filled: Filled | null } = { filled: null }
    const stop = watchFills((filled) => {
      if (filled.refresh) report.filled = filled
    })
    try {
      if (!refreshLibrary(fresh, shelves)) {
        if (mounted.current) setRefresh('no-worker')
        return
      }
      setIndex(fresh)
      // The count is watched while the worker works, so the reader sees it
      // move. The watch ends on the worker's report - not on every piece
      // being held, which on a refresh they all are from the first second -
      // or on the worker saying nothing is running any more, which is all a
      // worker the browser stopped part way can say.
      const until = Date.now() + REFRESH_WATCH_MS
      while (mounted.current && report.filled === null) {
        await new Promise((resolve) => setTimeout(resolve, REFRESH_POLL_MS))
        const now = await held()
        if (!mounted.current) return
        setHolding(now)
        const status = await fillStatus()
        if (!mounted.current) return
        if (status !== null && !status.busy) {
          // Fills run one at a time and this button waits for them, so the
          // last one the worker finished is this refresh.
          if (status.last?.refresh) report.filled = status.last
          break
        }
        // Without a worker to say, the clock is all there is.
        if (status === null && Date.now() >= until) break
      }
    } finally {
      stop()
    }
    if (!mounted.current) return
    void askWorker()
    const fell = report.filled ? shortfall(report.filled, paths(fresh, shelves)) : null
    setShort(fell)
    setRefresh(fell ? 'short' : 'idle')
  }

  /** Asks for this device's storage to be kept, and shows the answer. */
  const askToKeep = (): void => {
    void keep().then((answer) => {
      if (mounted.current) setKept(answer)
    })
  }

  // Asked again when the stand comes back or goes: a reader who opened this
  // screen on the way home watched their changes be delivered, under a line
  // that still said nobody was there.
  useEffect(() => {
    let cancelled = false
    void fetchHealth()
      .then((state) => {
        if (!cancelled) setHealth(state)
      })
      .catch(() => {
        if (!cancelled) setHealth(null)
      })
    return () => {
      cancelled = true
    }
  }, [sync.reachable])

  useEffect(() => {
    let cancelled = false
    void held().then((kept) => {
      if (!cancelled) setHolding(kept)
    })
    void installed().then((yes) => {
      if (!cancelled) setWorker(yes)
    })
    void fillStatus().then((status) => {
      if (cancelled) return
      setBusy(status?.busy ?? null)
      if (status?.last) setFilled(status.last)
    })
    void persisted().then((yes) => {
      if (!cancelled) setKept(yes)
    })
    // What the browser has set aside for this origin: the library cache, the
    // queue, the shell. An estimate, and one some browsers refuse to give.
    if (typeof navigator !== 'undefined' && navigator.storage && typeof navigator.storage.estimate === 'function') {
      void navigator.storage
        .estimate()
        .then((estimate) => {
          if (!cancelled && typeof estimate.usage === 'number') setUsage(estimate.usage)
        })
        .catch(() => undefined)
    }
    return () => {
      cancelled = true
    }
  }, [])

  /**
   * Keeps counting while the library is still arriving.
   *
   * The worker fills in the background and says nothing when it is done. Read
   * once on mount, the screen showed "Not ready for the road" to a reader
   * watching the last pieces land - and went on showing it until the page was
   * opened again. Seen on the stand with all 62 pieces already held.
   *
   * The watch stops as soon as everything wanted is there, so a screen left
   * open on a ready device is not polling a cache that will not change - and
   * as soon as the worker says nothing is fetching, because then the count
   * will not move either. The reason is on the screen; a report, a widened
   * shelf or a refresh starts the watch again.
   */
  useEffect(() => {
    if (refresh === 'running') return undefined
    if (holding === null) return undefined
    if (holding !== undefined && holding.index && countHeld(holding, index, keeping) >= want) return undefined
    if (busy === false) return undefined
    const timer = setInterval(() => {
      void held().then((kept) => {
        if (mounted.current) setHolding(kept)
      })
      void askWorker()
    }, FILL_POLL_MS)
    return () => {
      clearInterval(timer)
    }
  }, [holding, index, keeping, want, refresh, busy, askWorker])

  return (
    <div className="flex flex-col gap-8">
      <header className="flex flex-col gap-1 px-3">
        <h1 className="text-2xl font-semibold tracking-tight text-text">The stand</h1>
        <p className="text-sm text-dim">What this device knows about the library and the stand it came from.</p>
      </header>

      <Road
        state={readiness({
          secure: secure(),
          // A browser with no service workers at all fails the check the same
          // way as one where none is installed: either way nothing is held.
          worker: worker === undefined ? null : worker === null ? false : worker,
          index: holding === undefined ? null : holding === null ? false : holding.index,
          held: holding === undefined ? null : holding === null ? 0 : countHeld(holding, index, keeping),
          total: want,
          // A refresh the reader is watching is fetching, whatever the worker
          // said before it was asked.
          arrival: refresh === 'running' ? 'fetching' : arrival(busy, filled),
        })}
      />

      <OnYourScreen offer={offer} />

      <Facts title="This app">
        <Fact label="version" value={`v${__APP_VERSION__}`} />
      </Facts>

      <Facts title="The stand">
        {health === undefined ? (
          <Fact label="reaching" value="…" />
        ) : health === null ? (
          <Fact label="the stand" value="out of reach" />
        ) : (
          <>
            <Fact label="version" value={`v${health.version}`} />
            <Fact label="pieces" value={String(health.pieces)} />
            <Fact label="published" value={ago(health.indexed_seconds_ago)} />
          </>
        )}
      </Facts>

      <Facts title="On this device">
        {holding === undefined ? (
          <Fact label="library" value="…" />
        ) : holding === null ? (
          <Fact label="library" value="not held - this browser has no offline cache" />
        ) : (
          <Fact
            label="library"
            value={`${countHeld(holding, index, keeping)} of ${want} pieces held${
              keeping === null ? '' : ` on ${keeping.length} of ${index.sections.length} shelves`
            }${holding.index ? '' : ', without the index'}`}
          />
        )}
        {usage !== null ? <Fact label="storage" value={size(usage)} /> : null}
        {/* Whether the browser may clear it under pressure. Not shown where
            the browser cannot say: a line reading "unknown" is not something
            the reader can act on. */}
        {kept === true || kept === false ? (
          <Fact label="kept" value={kept ? 'until you clear it' : 'until the browser needs the space'} />
        ) : null}
        <Fact
          label="waiting"
          value={
            sync.waiting === 0
              ? 'nothing'
              : `${sync.waiting} ${sync.waiting === 1 ? 'change' : 'changes'}${sync.syncing ? ', sending' : ''}${
                  // The one thing on this screen a reader must see before
                  // closing the page.
                  sync.unkept > 0 ? ' - held only while this page is open; this browser will not keep them' : ''
                }`
          }
        />
      </Facts>

      {/* Which shelves ride along. The only choice on this screen, and it is
          a real one: a library of three hundred pieces is not all wanted in a
          bag. It is about this device, so it never reaches the stand. */}
      {holding !== null ? (
        <Shelves
          sections={index.sections}
          keeping={keeping}
          onChange={(next) => {
            setKeeping(next)
            choose(
              next,
              index.sections.map((section) => section.id),
            )
            // Widening takes effect on its own - the fill adds what is
            // missing. Narrowing only frees the space at the next refresh,
            // which the line under the button says.
            cacheLibrary(index, next)
            // Not known yet: the worker is asked again on the next count.
            setBusy(null)
            // Choosing what rides along is choosing to keep it here, and it
            // is a tap: the moment a browser that asks will ask.
            askToKeep()
          }}
        />
      ) : null}

      {/* Who is signed in. Only on a locked stand: an open one has no
          sessions, and a section saying "no devices" on a stand that never
          asks for a password would be answering a question nobody has. */}
      {session !== null && !session.open ? <Devices waiting={sync.waiting} /> : null}

      {/* The one thing to press. Not a setting: a reader who knows a piece
          was edited in the vault asks for the copy on this device to be
          replaced, and the count above shows it happening. */}
      {holding !== null ? (
        <div className="flex flex-col gap-2 px-3">
          <button
            type="button"
            onClick={() => {
              askToKeep()
              void refreshCache(keeping)
            }}
            disabled={refresh === 'running'}
            className="self-start rounded-lg border border-line px-3 py-1.5 text-sm text-text transition-colors hover:border-line-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent disabled:text-dim"
          >
            {refresh === 'running' ? 'Fetching the library again…' : 'Fetch the library again'}
          </button>
          <p className="text-xs leading-relaxed text-dim">
            {refresh === 'unreachable'
              ? 'The stand is out of reach; the copy on this device is unchanged.'
              : refresh === 'no-worker'
                ? 'This browser has no offline cache to refresh.'
                : refresh === 'short' && short !== null
                  ? short.reached
                    ? `The stand did not give ${short.total - short.fetched} of ${short.total} pieces; the copies of those on this device are as they were.`
                    : `The stand went out of reach part way through: ${short.fetched} of ${short.total} pieces were fetched again, and the rest are as they were.`
                  : 'Every piece of the shelves you keep is fetched again, and everything else is dropped - an edit published to the vault reaches this device now rather than the next time the piece is opened at home, and shelves you stopped keeping give their space back.'}
          </p>
        </div>
      ) : null}
    </div>
  )
}

/**
 * The devices signed in to this stand, and the one way to act on them.
 *
 * The list is for a question with one shape: is there something signed in
 * that should not be. So every row says what it is and when it was last used,
 * this device is marked, and the only button ends all of them.
 *
 * All of them, including this one. "All the others" reads as the kinder
 * option and is useless in the case the button exists for - a phone left
 * somewhere, the reader at a machine that is not theirs - where sparing "this
 * one" spares exactly the session that has to die.
 */
function Devices({ waiting }: { waiting: number }) {
  // `undefined` is "not asked yet"; `null` is "asked, and it did not answer".
  const [devices, setDevices] = useState<Device[] | null | undefined>(undefined)
  const [signingOut, setSigningOut] = useState(false)
  const [asked, setAsked] = useState(false)

  useEffect(() => {
    let cancelled = false
    void fetchDevices()
      .then((answer) => {
        if (!cancelled) setDevices(answer.devices)
      })
      .catch(() => {
        if (!cancelled) setDevices(null)
      })
    return () => {
      cancelled = true
    }
  }, [])

  const endAll = async (): Promise<void> => {
    setSigningOut(true)
    try {
      await signOutEverywhere()
      await forgetHeld()
    } finally {
      // Whatever happened, this device is signed out or the stand is out of
      // reach; either way the app has to ask again rather than carry on
      // showing a library it may no longer be allowed to read.
      window.location.reload()
    }
  }

  /**
   * Signs this device out, and only this one.
   *
   * What is waiting goes first: the stand is within reach at this moment, and
   * after the sign-out it would refuse the delivery. Then the device forgets
   * what it holds of the library and of the reader - signed out, it does not
   * ask the stand again, and away from home it went on opening both from its
   * copy. Anything that still could not be delivered stays queued for the
   * next sign-in here: it is the reader's work, not the device's.
   */
  const endThis = async (): Promise<void> => {
    setSigningOut(true)
    try {
      await drain()
      await signOut()
      await forgetHeld()
    } finally {
      window.location.reload()
    }
  }

  return (
    <section className="flex flex-col gap-2">
      <h2 className="px-3 text-sm font-medium text-text">Signed in</h2>
      {devices === undefined ? (
        <p className="px-3 text-sm text-dim">Asking…</p>
      ) : devices === null ? (
        <p className="px-3 text-sm text-dim">The stand is out of reach, so what is signed in cannot be said.</p>
      ) : (
        <>
          <ul className="mx-3 flex flex-col divide-y divide-line rounded-lg border border-line">
            {devices.map((device) => (
              <li key={`${device.device}-${device.started}`} className="flex flex-col gap-0.5 px-3 py-2">
                <span className="text-sm text-text">
                  {device.device}
                  {device.current ? <span className="ml-2 text-xs text-dim">this device</span> : null}
                </span>
                {/* Both dates, because the label alone does not tell two
                    phones apart - and a list of three "Android phone" rows is
                    what a household actually has. The question the reader
                    brings here is whether something is signed in that should
                    not be, and that is answered by when it signed in: a phone
                    from a month ago used an hour ago is a different story
                    from one that signed in today. */}
                <span className="text-xs text-dim">
                  signed in {since(device.started)} · last used {since(device.seen)}
                </span>
              </li>
            ))}
          </ul>

          <div className="flex flex-col gap-2 px-3 pt-1">
            {asked ? (
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={() => {
                    void endAll()
                  }}
                  disabled={signingOut}
                  className="rounded-lg border border-warn px-3 py-1.5 text-sm text-text transition-colors hover:bg-soft focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent disabled:text-dim"
                >
                  {signingOut ? 'Signing out…' : `Sign out all ${devices.length}`}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setAsked(false)
                  }}
                  disabled={signingOut}
                  className="rounded-lg px-3 py-1.5 text-sm text-dim transition-colors hover:text-text focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
                >
                  Keep them
                </button>
              </div>
            ) : (
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={() => {
                    void endThis()
                  }}
                  disabled={signingOut}
                  className="rounded-lg border border-line px-3 py-1.5 text-sm text-text transition-colors hover:border-line-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent disabled:text-dim"
                >
                  {signingOut ? 'Signing out…' : 'Sign out this device'}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setAsked(true)
                  }}
                  disabled={signingOut}
                  className="rounded-lg border border-line px-3 py-1.5 text-sm text-text transition-colors hover:border-line-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent disabled:text-dim"
                >
                  Sign out everywhere
                </button>
              </div>
            )}
            <p className="text-xs leading-relaxed text-dim">
              {asked
                ? 'Every device signs in again, this one included - there is no way to spare it, because the reason to press this is usually a device you are not holding.'
                : `This device: what is waiting is delivered first${
                    waiting > 0 ? ` (${waiting} ${waiting === 1 ? 'change' : 'changes'} now)` : ''
                  }, then the library and your marks leave it. Everywhere: every session on the stand ends, this one included - for a phone left somewhere, or a browser signed in on a machine that is not yours.`}
            </p>
          </div>
        </>
      )}
    </section>
  )
}

/**
 * The answer, and the four things it is made of.
 *
 * The verdict is a sentence, not a badge: "Ready for the road." is read at a
 * glance and understood without learning what a colour means. The checks
 * under it are always all four - a reader who is not ready wants to see what
 * does work as much as what does not - and only the failing one carries its
 * explanation, because the others explain nothing worth the room.
 */
function Road({ state }: { state: Readiness }) {
  return (
    <section className="flex flex-col gap-3">
      <header className="flex flex-col gap-1 px-3">
        {/* The verdict is ordinary text, not a coloured one. `good` and `warn`
            are display tones: measured on the light theme they come out at
            4.1:1 against the page, and this is the sentence the reader acts
            on. The colour lives in the marks below, where it is an icon
            beside a label rather than the label itself. */}
        <h2 className="text-lg font-medium text-text">{verdict(state)}</h2>
        {state.blocker ? <p className="text-sm leading-relaxed text-dim">{state.blocker.detail}</p> : null}
      </header>

      <ul className="mx-3 flex flex-col divide-y divide-line rounded-lg border border-line">
        {state.checks.map((check) => (
          <Requirement key={check.id} check={check} />
        ))}
      </ul>
    </section>
  )
}

/** One check: whether it holds, and what it is. */
function Requirement({ check }: { check: Check }) {
  const [Icon, tone] =
    check.state === 'yes'
      ? [CheckIcon, 'text-good']
      : check.state === 'no'
        ? [CrossIcon, 'text-warn']
        : [PendingIcon, 'text-faint']

  return (
    <li className="flex items-center gap-2.5 px-3 py-2">
      <Icon size={14} className={tone} />
      <span className={`text-sm ${check.state === 'yes' ? 'text-dim' : 'text-text'}`}>{check.label}</span>
    </li>
  )
}

/**
 * Putting the reader on the phone's own screen.
 *
 * Shown only where it is worth showing: an app already installed says
 * nothing, because the reader has done the thing being suggested, and a page
 * over plain http says nothing either - no browser installs one, and the
 * steps would lead to a menu item that is not there. Where the browser offers
 * a prompt there is a button; where it does not - iOS, which installs from
 * the share sheet, or an Android browser that keeps it in its menu - there
 * are the words, because a button that cannot work is worse than none.
 */
function OnYourScreen({ offer }: { offer: boolean }) {
  // Asked at render rather than held in state: it changes when the reader
  // opens the installed app, which is a different page load.
  if (standalone() || !secure()) return null

  return (
    <section className="flex flex-col gap-2 px-3">
      <h2 className="text-sm font-medium text-text">On your screen</h2>
      {offer ? (
        <button
          type="button"
          onClick={() => {
            void install()
          }}
          className="self-start rounded-lg border border-line px-3 py-1.5 text-sm text-text transition-colors hover:border-line-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
        >
          Put rhapsod on this device
        </button>
      ) : null}
      <p className="text-xs leading-relaxed text-dim">
        {offer
          ? 'Installed, the library opens by its own icon rather than by an address on your home network - and opens without the browser around it.'
          : 'This browser installs from its own menu: on iPhone, Share and then "Add to Home Screen"; on Android, the browser menu and then "Install app" or "Add to Home screen". The library then opens by its icon rather than by an address on your home network.'}
      </p>
    </section>
  )
}

/**
 * The shelves this device keeps for the road.
 *
 * A list of checkboxes rather than a set of packages to install: the reader
 * is saying what they want with them, not managing downloads. "All of them"
 * is its own row at the top because it is the common answer and the default,
 * and because unticking it one shelf at a time would be tedious in a library
 * of twenty shelves.
 */
function Shelves({
  sections,
  keeping,
  onChange,
}: {
  sections: Section[]
  keeping: Chosen
  onChange: (next: Chosen) => void
}) {
  const all = keeping === null

  const toggle = (id: string): void => {
    // Starting from "all of them" means every shelf is on, so unticking one
    // has to name the rest rather than leave the list empty.
    const now = keeping ?? sections.map((section) => section.id)
    const next = now.includes(id) ? now.filter((kept) => kept !== id) : [...now, id]
    onChange(next.length === sections.length ? null : next)
  }

  return (
    <section className="flex flex-col gap-2">
      <h2 className="px-3 text-sm font-medium text-text">Kept on this device</h2>
      <ul className="mx-3 flex flex-col divide-y divide-line rounded-lg border border-line">
        <li>
          <Shelf
            label="All of them"
            note={`${sections.length} shelves`}
            on={all}
            onToggle={() => {
              // Unticking "all of them" keeps nothing: the reader is about to
              // say what they want, and starting from an empty list is fewer
              // taps than unticking twenty shelves.
              onChange(all ? [] : null)
            }}
          />
        </li>
        {sections.map((section) => (
          <li key={section.id}>
            <Shelf
              label={section.title}
              note={`${section.pieces} ${section.pieces === 1 ? 'piece' : 'pieces'}`}
              on={holds(keeping, section.id)}
              onToggle={() => {
                toggle(section.id)
              }}
            />
          </li>
        ))}
      </ul>
      <p className="px-3 text-xs leading-relaxed text-dim">
        Shelves you add are fetched in the background. Shelves you remove stay on the device until you fetch the
        library again below - nothing is deleted from under a piece you may be halfway through.
      </p>
    </section>
  )
}

/** One shelf, and whether it rides along. */
function Shelf({
  label,
  note,
  on,
  onToggle,
}: {
  label: string
  note: string
  on: boolean
  onToggle: () => void
}) {
  // `min-h-11` is 44px: a checkbox row is hit with a thumb on a phone, and
  // the text alone left it at 32.
  return (
    <label className="flex min-h-11 cursor-pointer items-center gap-3 px-3 py-2 transition-colors hover:bg-soft">
      <input
        type="checkbox"
        checked={on}
        onChange={onToggle}
        className="size-4 shrink-0 accent-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
      />
      <span className={`flex-1 text-sm ${on ? 'text-text' : 'text-dim'}`}>{label}</span>
      <span className="shrink-0 font-mono text-xs tabular-nums text-faint">{note}</span>
    </label>
  )
}

/** A group of facts under a heading. */
function Facts({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="flex flex-col gap-2">
      <h2 className="px-3 text-sm font-medium text-text">{title}</h2>
      <dl className="mx-3 flex flex-col divide-y divide-line rounded-lg border border-line">{children}</dl>
    </section>
  )
}

/** One fact: what it is called, and what it is. */
function Fact({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-baseline justify-between gap-4 px-3 py-2">
      <dt className="font-mono text-xs text-dim">{label}</dt>
      <dd className="text-right text-sm text-text">{value}</dd>
    </div>
  )
}
