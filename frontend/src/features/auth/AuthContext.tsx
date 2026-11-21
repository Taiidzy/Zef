import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useState,
  type ReactNode,
} from 'react'
import { api, setCsrf } from '../../services/api'
import type { AuthStatus, PublicUser } from '../../types'

interface AuthContextValue {
  user: PublicUser | null
  loading: boolean
  csrf: string | null
  login: (username: string, password: string) => Promise<void>
  logout: () => Promise<void>
  refresh: () => Promise<void>
}

const AuthContext = createContext<AuthContextValue | undefined>(undefined)

export function AuthProvider({ children }: { children: ReactNode }) {
  const [user, setUser] = useState<PublicUser | null>(null)
  const [csrf, setCsrfState] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)

  const refresh = useCallback(async () => {
    try {
      const status = await api.get<AuthStatus>('/auth/status')
      setUser(status.user)
      setCsrfState(status.csrf)
      setCsrf(status.csrf)
    } catch {
      setUser(null)
      setCsrfState(null)
      setCsrf(null)
    } finally {
      setLoading(false)
    }
  }, [])

  /* eslint-disable react/set-state-in-effect */
  useEffect(() => {
    refresh()
  }, [refresh])
  /* eslint-enable react/set-state-in-effect */

  const login = useCallback(async (username: string, password: string) => {
    const res = await api.post<{ user: PublicUser; csrf: string }>('/auth/login', {
      username,
      password,
    })
    setUser(res.user)
    setCsrfState(res.csrf)
    setCsrf(res.csrf)
  }, [])

  const logout = useCallback(async () => {
    try {
      await api.post('/auth/logout')
    } catch {
      /* ignore */
    }
    setUser(null)
    setCsrfState(null)
    setCsrf(null)
  }, [])

  return (
    <AuthContext.Provider value={{ user, loading, csrf, login, logout, refresh }}>
      {children}
    </AuthContext.Provider>
  )
}

// oxlint-disable-next-line react/only-export-components
export function useAuth() {
  const ctx = useContext(AuthContext)
  if (!ctx) throw new Error('useAuth must be used within AuthProvider')
  return ctx
}
