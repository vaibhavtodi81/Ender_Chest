export type CachedAccount = {
  role: string
  accountStatus: string
  memberId: string | null
}

type StoredAccount = {
  account: CachedAccount
  fetchedAt: number
}

const STORAGE_KEY = 'ec:account-cache'
const FRESH_MS = 60_000
const MAX_STALE_MS = 10 * 60_000

let memoryCache: StoredAccount | null = null

function readStorage(): StoredAccount | null {
  if (memoryCache) return memoryCache
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY)
    if (!raw) return null
    const parsed = JSON.parse(raw) as StoredAccount
    if (!parsed?.account || typeof parsed.fetchedAt !== 'number') return null
    if (Date.now() - parsed.fetchedAt > MAX_STALE_MS) {
      window.localStorage.removeItem(STORAGE_KEY)
      return null
    }
    memoryCache = parsed
    return parsed
  } catch {
    return null
  }
}

export function getCachedAccount(): { account: CachedAccount; isFresh: boolean } | null {
  const entry = readStorage()
  if (!entry) return null
  return {
    account: entry.account,
    isFresh: Date.now() - entry.fetchedAt < FRESH_MS,
  }
}

export function setCachedAccount(account: CachedAccount): void {
  const entry: StoredAccount = { account, fetchedAt: Date.now() }
  memoryCache = entry
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(entry))
  } catch {
    // Ignore storage quota / private-browsing failures.
  }
}

export function clearCachedAccount(): void {
  memoryCache = null
  try {
    window.localStorage.removeItem(STORAGE_KEY)
  } catch {
    // Ignore storage errors.
  }
}
