import { expect, test, type Page } from '@playwright/test'

/**
 * The library holds: the promise this app exists to make.
 *
 * Every assertion here is about something no unit test can see. The worker
 * registering is the browser's decision; the cache filling is the worker's
 * doing; opening with the stand switched off is the whole point and involves
 * neither. On 2026-09-07 this broke and nothing said so.
 */

/** How long the background fill is given before a test stops waiting. */
const FILL_MS = 20_000

/** Puts the stand out of reach, or back. */
async function reachable(page: Page, yes: boolean): Promise<void> {
  const response = await page.request.get(`/road/reachable?yes=${yes ? 'yes' : 'no'}`)
  expect(response.ok(), 'the road stand should answer its own switch').toBe(true)
}

/** What the worker has actually cached, read from the cache itself. */
async function cached(page: Page): Promise<string[]> {
  return page.evaluate(async () => {
    const cache = await caches.open('rhapsod-library-2')
    return (await cache.keys()).map((request) => new URL(request.url).pathname).sort()
  })
}

/** Waits until the worker has cached every path given. */
async function fills(page: Page, paths: string[]): Promise<void> {
  await expect
    .poll(async () => (await cached(page)).filter((path) => paths.includes(path)).length, { timeout: FILL_MS })
    .toBe(paths.length)
}

test.beforeEach(async ({ page }) => {
  await page.request.get('/road/reset')
  await reachable(page, true)
})

test('the worker registers and holds the whole library', async ({ page }) => {
  await page.goto('/')
  await expect(page.getByRole('link', { name: /Physics/ })).toBeVisible()

  // The browser's own answer, not ours: a worker the app believes it
  // registered but the browser refused is the failure being guarded against.
  await expect
    .poll(async () => page.evaluate(async () => (await navigator.serviceWorker.getRegistration('/')) !== undefined), {
      timeout: FILL_MS,
    })
    .toBe(true)

  await fills(page, [
    '/api/library',
    '/api/topics',
    '/api/pieces/01-physics/entropy',
    '/api/pieces/01-physics/light',
    '/api/pieces/02-myths/icarus',
  ])
})

test('the very first visit fills the library, without a second one', async ({ page }) => {
  // The worker is still installing when the index arrives, so there may be no
  // controller to post the fill to. Dropped, the device holds nothing until
  // the reader happens to come back - seen on the stand as 0 of 62 cached,
  // with the screen honestly reporting it was not ready.
  //
  // HONEST LIMIT: this passes with `postWhenReady` disabled too. Against a
  // stand on the same machine the worker activates before the index arrives,
  // so the race this guards never opens here; on the Pi, over the network,
  // it opens every time. The test holds the behaviour rather than proving
  // the race - the proof was a cold browser against the real stand.
  //
  // No reload anywhere in it: that part is the assertion.
  await page.goto('/stand')

  await expect(page.getByRole('heading', { name: 'Ready for the road.', exact: true })).toBeVisible({
    timeout: FILL_MS,
  })
})

test('the library opens with the stand out of reach', async ({ page }) => {
  await page.goto('/')
  await fills(page, ['/api/library', '/api/pieces/02-myths/icarus'])

  // The train. The app is not reloaded first: this is the reader closing the
  // door behind them and opening the reader on the platform.
  await reachable(page, false)
  await page.reload()

  await expect(page.getByRole('link', { name: /Physics/ })).toBeVisible()
  await expect(page.getByRole('link', { name: /Myths/ })).toBeVisible()
})

test('a piece rewritten at home is the one read on the train', async ({ page }) => {
  await page.goto('/')
  await fills(page, ['/api/pieces/01-physics/entropy', '/api/pieces/02-myths/icarus'])

  // The author publishes another version while the phone is at home; the
  // reader opens the app and does not open the piece.
  await page.request.get('/road/rewrite?piece=02-myths/icarus')
  await page.reload()
  await expect
    .poll(
      () =>
        page.evaluate(async () => {
          const cache = await caches.open('rhapsod-library-2')
          const held = await cache.match('/api/pieces/02-myths/icarus')
          return held === undefined ? null : ((await held.json()) as { rev: string }).rev
        }),
      { timeout: FILL_MS },
    )
    .toBe('02-myths/icarus@1')

  await reachable(page, false)
  await page.goto('/read/02-myths/icarus')
  await expect(page.getByText('Icarus begins anew.')).toBeVisible()
})

test('the end of a piece offers the next one with the stand out of reach', async ({ page }) => {
  await page.goto('/')
  await fills(page, ['/api/library', '/api/pieces/01-physics/entropy', '/api/pieces/02-myths/icarus'])

  await reachable(page, false)
  await page.goto('/read/01-physics/entropy')
  await page.getByRole('button', { name: 'Mark as read' }).click()

  // From another shelf first, and the shelf just read for whoever stays.
  await expect(page.getByRole('link', { name: 'On this shelf: Light' })).toBeVisible()
  await page.getByRole('link', { name: /Next, unread/ }).click()
  await expect(page.getByText('Icarus begins here.')).toBeVisible()
})

test('a neighbour is a link by the name of its file, and knows who leads to it', async ({ page }) => {
  await page.goto('/read/01-physics/entropy')
  const neighbour = page.getByRole('link', { name: 'Sunlight' })
  await expect(neighbour).toHaveAttribute('href', '/read/01-physics/light')
  await neighbour.click()

  await expect(page.getByRole('heading', { name: 'Light', level: 1 })).toBeVisible()
  const from = page.getByRole('region', { name: 'Linked from' })
  // Opened a moment ago, so it says so.
  await expect(from.getByRole('link', { name: 'Entropy' })).toBeVisible()
  await expect(from.getByText('reading')).toBeVisible()
})

test('back returns to the place that was left, and a finished piece opens at its top', async ({ page }) => {
  await page.goto('/read/01-physics/entropy')
  const neighbour = page.getByRole('link', { name: 'Sunlight' })
  await neighbour.scrollIntoViewIfNeeded()
  await page.getByRole('button', { name: 'Mark as read' }).click()
  await neighbour.click()
  await expect(page.getByRole('heading', { name: 'Light', level: 1 })).toBeVisible()

  await page.goBack()
  await expect(page.getByRole('button', { name: 'Read · mark unread' })).toBeAttached()
  await expect(neighbour).toBeInViewport()

  // Opened again rather than gone back to: from the top, where what is said
  // about the piece stands.
  await page.goto('/section/01-physics')
  await page.getByRole('link', { name: /Entropy/ }).click()
  await expect(page.getByText('Entropy begins here.')).toBeInViewport()
})

test('a piece is readable with the stand out of reach', async ({ page }) => {
  await page.goto('/')
  await fills(page, ['/api/pieces/02-myths/icarus'])

  await reachable(page, false)
  await page.reload()

  await page.getByRole('link', { name: /Myths/ }).click()
  await page.getByRole('link', { name: /Icarus/ }).click()
  // The text itself, not the title: a title comes from the index, and an
  // index without the pieces is the gap this proves is closed.
  await expect(page.getByText('Icarus begins here.')).toBeVisible()
})

test('the stand screen says the device is ready for the road', async ({ page }) => {
  await page.goto('/')
  await fills(page, [
    '/api/library',
    '/api/pieces/01-physics/entropy',
    '/api/pieces/01-physics/light',
    '/api/pieces/02-myths/icarus',
  ])

  await page.goto('/stand')
  // The verdict is the answer a reader acts on; a screen that says "ready"
  // while the cache is empty is the defect this whole gate exists for.
  await expect(page.getByRole('heading', { name: 'Ready for the road.', exact: true })).toBeVisible({ timeout: FILL_MS })
})

test('the verdict turns to ready while the screen is open', async ({ page }) => {
  // Straight to the stand screen on a device holding nothing: the fill starts
  // now and finishes while the reader is looking at the answer. Read once on
  // mount, the screen said "Not ready" until the page was opened again -
  // which is exactly when a reader is deciding whether they can leave.
  await page.goto('/stand')
  await expect(page.getByRole('heading', { name: /the road/ })).toBeVisible()

  await expect(page.getByRole('heading', { name: 'Ready for the road.', exact: true })).toBeVisible({ timeout: FILL_MS })
})

test('a deep link opens with the stand out of reach', async ({ page }) => {
  await page.goto('/')
  await fills(page, ['/api/pieces/01-physics/entropy'])

  await reachable(page, false)
  // Not a reload of a page already open: a navigation the worker has to
  // answer with the app itself, which is a different code path in `sw.js`.
  await page.goto('/read/01-physics/entropy')

  await expect(page.getByText('Entropy begins here.')).toBeVisible()
})

test('keeping one shelf holds that shelf and not the other', async ({ page }) => {
  await page.goto('/stand')

  // Narrow the selection to the shelf with one piece on it.
  await page.getByRole('checkbox', { name: 'All of them' }).uncheck()
  await page.getByRole('checkbox', { name: 'Myths' }).check()

  // A fill only adds, so the shelves dropped leave on the refresh the reader
  // asks for - which is the button below the list.
  await page.getByRole('button', { name: /Fetch the library again/ }).click()

  await expect
    .poll(async () => (await cached(page)).filter((path) => path.startsWith('/api/pieces/')), { timeout: FILL_MS })
    .toEqual(['/api/pieces/02-myths/icarus'])

  // And the index stays, whatever shelves were given up: without it the app
  // cannot start away from the stand at all.
  expect(await cached(page)).toContain('/api/library')
})
