import { useEffect, useState, type FormEvent } from 'react'
import { useNavigate, useLocation } from 'react-router-dom'
import { motion } from 'motion/react'
import { FiLogIn } from 'react-icons/fi'
import { useAuth } from './AuthContext'
import { api } from '../../services/api'
import { Spinner } from '../../components/ui'

export default function Login() {
  const { login } = useAuth()
  const navigate = useNavigate()
  const location = useLocation()
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [error, setError] = useState('')
  const [loading, setLoading] = useState(false)
  const [checkingSetup, setCheckingSetup] = useState(true)

  useEffect(() => {
    ;(async () => {
      try {
        const s = await api.get<{ setup_required: boolean }>('/auth/setup_required')
        if (s.setup_required) {
          navigate('/setup', { replace: true })
          return
        }
      } catch {
        /* ignore */
      } finally {
        setCheckingSetup(false)
      }
    })()
  }, [navigate])

  if (checkingSetup) {
    return (
      <div className="min-h-screen flex items-center justify-center app-bg">
        <Spinner size={32} />
      </div>
    )
  }

  const onSubmit = async (e: FormEvent) => {
    e.preventDefault()
    setError('')
    setLoading(true)
    try {
      await login(username.trim(), password)
      const from = (location.state as { from?: string } | null)?.from || '/'
      navigate(from, { replace: true })
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Ошибка входа')
    } finally {
      setLoading(false)
    }
  }

  return (
    <div className="min-h-screen app-bg relative flex items-center justify-center p-4">
      <motion.div
        initial={{ opacity: 0, y: 18 }}
        animate={{ opacity: 1, y: 0 }}
        className="w-full max-w-[420px] relative z-10"
      >
        <div className="glass-strong rounded-3xl p-8 sm:p-10 shadow-card">
          <div className="flex flex-col items-center mb-8">
            <div className="w-14 h-14 rounded-2xl bg-gradient-to-br from-accent-400 to-burgundy-800 grid place-items-center text-white font-black text-2xl shadow-glow mb-4">
              Z
            </div>
            <h1 className="text-2xl font-bold text-white tracking-tight">С возвращением</h1>
            <p className="text-sm text-ink-400 mt-1.5">Войдите в свой аккаунт Zef</p>
          </div>

          <form onSubmit={onSubmit} className="flex flex-col gap-4">
            <div>
              <label className="field-label">Имя пользователя</label>
              <input
                className="field"
                placeholder="admin"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                autoComplete="username"
                required
              />
            </div>
            <div>
              <label className="field-label">Пароль</label>
              <input
                className="field"
                type="password"
                placeholder="••••••••"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                autoComplete="current-password"
                required
              />
            </div>
            {error && (
              <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-3.5 py-2.5">
                {error}
              </div>
            )}
            <button type="submit" disabled={loading} className="btn btn-primary h-12 justify-center disabled:opacity-60 text-base">
              {loading ? <Spinner size={18} /> : <FiLogIn size={18} />}
              Войти
            </button>
          </form>
        </div>
        <p className="text-center text-xs text-ink-400 mt-6">
          Домашний кинотеатр · Zef Media Server
        </p>
      </motion.div>
    </div>
  )
}
