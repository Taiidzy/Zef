import { useEffect, useState, type FormEvent } from 'react'
import { useNavigate } from 'react-router-dom'
import { motion } from 'motion/react'
import { api, setCsrf } from '../../services/api'
import { Spinner } from '../../components/ui'
import { useAuth } from './AuthContext'

export default function Setup() {
  const navigate = useNavigate()
  const { refresh } = useAuth()
  const [username, setUsername] = useState('')
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [password2, setPassword2] = useState('')
  const [error, setError] = useState('')
  const [loading, setLoading] = useState(false)
  const [allowed, setAllowed] = useState(false)
  const [checking, setChecking] = useState(true)

  useEffect(() => {
    ;(async () => {
      try {
        const s = await api.get<{ setup_required: boolean }>('/auth/setup_required')
        if (!s.setup_required) {
          navigate('/login', { replace: true })
          return
        }
        setAllowed(true)
      } catch {
        /* ignore */
      } finally {
        setChecking(false)
      }
    })()
  }, [navigate])

  if (checking) {
    return (
      <div className="min-h-screen flex items-center justify-center app-bg">
        <Spinner size={32} />
      </div>
    )
  }

  if (!allowed) return null

  const onSubmit = async (e: FormEvent) => {
    e.preventDefault()
    setError('')
    if (password.length < 6) {
      setError('Пароль должен содержать минимум 6 символов')
      return
    }
    if (password !== password2) {
      setError('Пароли не совпадают')
      return
    }
    setLoading(true)
    try {
      const res = await api.post<{ user: unknown; csrf: string }>('/auth/setup', {
        username: username.trim(),
        email: email.trim() || null,
        password,
      })
      setCsrf(res.csrf)
      await refresh()
      navigate('/', { replace: true })
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Ошибка регистрации')
    } finally {
      setLoading(false)
    }
  }

  return (
    <div className="min-h-screen app-bg relative flex items-center justify-center p-4">
      <motion.div
        initial={{ opacity: 0, y: 18 }}
        animate={{ opacity: 1, y: 0 }}
        className="w-full max-w-[440px] relative z-10"
      >
        <div className="glass-strong rounded-3xl p-8 sm:p-10 shadow-card">
          <div className="flex flex-col items-center mb-8">
            <div className="w-14 h-14 rounded-2xl bg-gradient-to-br from-accent-400 to-burgundy-800 grid place-items-center text-white font-black text-2xl shadow-glow mb-4">
              Z
            </div>
            <h1 className="text-2xl font-bold text-white tracking-tight">Первоначальная настройка</h1>
            <p className="text-sm text-ink-400 mt-1.5 text-center leading-relaxed">
              Создайте первого пользователя — он получит роль администратора.
              <br />
              Эта регистрация доступна только один раз.
            </p>
          </div>

          <form onSubmit={onSubmit} className="flex flex-col gap-4">
            <div>
              <label className="field-label">Имя пользователя</label>
              <input className="field" placeholder="admin" value={username} onChange={(e) => setUsername(e.target.value)} required />
            </div>
            <div>
              <label className="field-label">Email (необязательно)</label>
              <input className="field" type="email" placeholder="you@example.com" value={email} onChange={(e) => setEmail(e.target.value)} />
            </div>
            <div>
              <label className="field-label">Пароль</label>
              <input className="field" type="password" value={password} onChange={(e) => setPassword(e.target.value)} required />
            </div>
            <div>
              <label className="field-label">Повторите пароль</label>
              <input className="field" type="password" value={password2} onChange={(e) => setPassword2(e.target.value)} required />
            </div>
            {error && (
              <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-3.5 py-2.5">
                {error}
              </div>
            )}
            <button type="submit" disabled={loading} className="btn btn-primary h-12 justify-center disabled:opacity-60 text-base">
              {loading ? <Spinner size={18} /> : 'Создать администратора'}
            </button>
          </form>
        </div>
      </motion.div>
    </div>
  )
}
