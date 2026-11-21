import { useCallback, useEffect, useRef, useState } from 'react'
import { ApiError } from '../services/api'

/**
 * Loads `loader` result into state and refreshes it on `reload()`.
 *
 * Two states are kept apart so a background refresh never blanks the screen:
 *
 * - `loading` — the initial load (first mount, or when `deps` changed, i.e.
 *   the page is showing a new resource). This is the only moment a page
 *   should render a spinner/skeleton.
 * - `refreshing` — a subsequent refresh triggered by `reload()`. Previous
 *   `data` stays visible and is replaced in place, so lists keep updating
 *   their progress, speeds and statuses without flickering.
 *
 * A failed refresh keeps the already loaded `data`: a temporary qBittorrent
 * outage only surfaces through `error`, it never wipes the list.
 */
export function useApi<T>(loader: () => Promise<T>, deps: unknown[] = []) {
  const [data, setData] = useState<T | null>(null)
  const [loading, setLoading] = useState(true)
  const [refreshing, setRefreshing] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [tick, setTick] = useState(0)
  const prevDeps = useRef<unknown[] | null>(null)

  useEffect(() => {
    let alive = true
    const initial =
      prevDeps.current === null ||
      prevDeps.current.length !== deps.length ||
      prevDeps.current.some((v, i) => v !== deps[i])
    prevDeps.current = deps

    if (initial) {
      setLoading(true)
      setError(null)
    } else {
      setRefreshing(true)
    }

    loader()
      .then((d) => {
        if (!alive) return
        setData(d)
        setError(null)
      })
      .catch((e: unknown) => {
        if (!alive) return
        // Keep whatever is already on screen; only surface the message.
        setError(e instanceof ApiError ? e.message : 'Ошибка загрузки')
      })
      .finally(() => {
        if (!alive) return
        setLoading(false)
        setRefreshing(false)
      })
    return () => {
      alive = false
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, tick])

  return {
    data,
    loading,
    refreshing,
    error,
    // Consumers may safely use this in event-stream effects without opening
    // a new EventSource after every refresh.
    reload: useCallback(() => setTick((t) => t + 1), []),
  }
}
