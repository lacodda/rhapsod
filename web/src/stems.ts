/**
 * What the forms of a word have in common, by the Snowball stemmers.
 *
 * The stand works it out with `rust-stemmers`; this is the package that agrees
 * with it on every word of the vocabularies Snowball publishes (ADR 0009). It
 * is WebAssembly and larger than the app, so it is fetched by the first search
 * and not by the shelves: import this file with `import()`.
 */

import { english, russian } from 'multilingual-stemmer'

import type { Stem } from '@/find'

const known = new Map<string, string>()

/**
 * The language is told by the script: Cyrillic is Russian, Latin is English,
 * and a word in anything else is found as it stands.
 *
 * Each word is worked out once. A library repeats its words, and a search asks
 * about them again with every letter typed.
 */
export const stem: Stem = (word) => {
  const before = known.get(word)
  if (before !== undefined) return before
  const found = /[\u0400-\u04ff]/u.test(word) ? russian(word) : /[a-z]/iu.test(word) ? english(word) : word
  known.set(word, found)
  return found
}
