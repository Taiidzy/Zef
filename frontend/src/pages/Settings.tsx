import { useEffect, useState, type FormEvent, type ReactNode } from 'react'
import { motion } from 'motion/react'
import {
  FiActivity,
  FiDownloadCloud,
  FiHardDrive,
  FiKey,
  FiSun,
  FiTrash2,
  FiUser,
  FiUsers,
} from 'react-icons/fi'
import { useAuth } from '../features/auth/AuthContext'
import { api } from '../services/api'
import { useApi } from '../hooks/useApi'
import type {
  PublicUser,
  Settings as SettingsType,
  SystemStatus,
  TranscoderStatus,
} from '../types'
import { Avatar, Button, EmptyState, Spinner, Toggle } from '../components/ui'

const TABS = [
  { key: 'profile', label: 'Профиль', icon: FiUser },
  { key: 'users', label: 'Пользователи', icon: FiUsers, admin: true },
  { key: 'qb', label: 'qBittorrent', icon: FiDownloadCloud, admin: true },
  { key: 'media', label: 'Хранилище', icon: FiHardDrive, admin: true },
  { key: 'ambient', label: 'Подсветка', icon: FiSun, admin: true },
  { key: 'system', label: 'Система', icon: FiActivity, admin: true },
]

export default function Settings() {
  const { user } = useAuth()
  const [tab, setTab] = useState('profile')
  const isAdmin = user?.role === 'admin'
  const visibleTabs = TABS.filter((t) => !t.admin || isAdmin)

  return (
    <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }} className="max-w-5xl mx-auto px-4 sm:px-6 lg:px-8 py-6 pb-24">
      <h1 className="text-3xl font-black text-white tracking-tight mb-6">Настройки</h1>

      <div className="flex gap-2 mb-8 flex-wrap">
        {visibleTabs.map((t) => (
          <button
            key={t.key}
            onClick={() => setTab(t.key)}
            className={[
              'flex items-center gap-2 px-4 py-2 rounded-xl text-sm font-medium transition-all border',
              tab === t.key
                ? 'glass-strong text-white border-accent-500/40'
                : 'text-ink-300 border-white/5 hover:bg-white/5',
            ].join(' ')}
          >
            <t.icon size={16} />
            {t.label}
          </button>
        ))}
      </div>

      {tab === 'profile' && <ProfileTab />}
      {tab === 'users' && isAdmin && <UsersTab />}
      {tab === 'qb' && isAdmin && <QbTab />}
      {tab === 'ambient' && isAdmin && <AmbientTab />}
      {tab === 'media' && isAdmin && <MediaTab />}
      {tab === 'system' && isAdmin && <SystemTab />}
    </motion.div>
  )
}

function Card({ children, title }: { children: ReactNode; title?: string }) {
  return (
    <div className="glass rounded-2xl p-6">
      {title && <h2 className="text-lg font-bold text-white mb-4">{title}</h2>}
      {children}
    </div>
  )
}

function ProfileTab() {
  const { user } = useAuth()
  const [email, setEmail] = useState(user?.email || '')
  const [current, setCurrent] = useState('')
  const [newPass, setNewPass] = useState('')
  const [msg, setMsg] = useState('')
  const [err, setErr] = useState('')
  const [loading, setLoading] = useState(false)

  const submit = async (e: FormEvent) => {
    e.preventDefault()
    setMsg('')
    setErr('')
    setLoading(true)
    try {
      await api.patch('/users/me', {
        email: email.trim() || null,
        current_password: newPass ? current : undefined,
        new_password: newPass || undefined,
      })
      setMsg('Изменения сохранены')
      setCurrent('')
      setNewPass('')
    } catch (error) {
      setErr(error instanceof Error ? error.message : 'Ошибка')
    } finally {
      setLoading(false)
    }
  }

  return (
    <Card title="Профиль">
      <form onSubmit={submit} className="flex flex-col gap-5 max-w-md">
        <div className="flex items-center gap-4">
          <Avatar name={user?.username} size="lg" />
          <div>
            <div className="text-white font-semibold">{user?.username}</div>
            <div className="text-xs text-ink-400 capitalize">{user?.role}</div>
          </div>
        </div>
        <div>
          <label className="field-label">Email</label>
          <input className="field" value={email} onChange={(e) => setEmail(e.target.value)} type="email" />
        </div>
        <hr className="border-white/5" />
        <div className="text-sm font-semibold text-white">Смена пароля</div>
        <div>
          <label className="field-label">Текущий пароль</label>
          <input className="field" type="password" value={current} onChange={(e) => setCurrent(e.target.value)} />
        </div>
        <div>
          <label className="field-label">Новый пароль</label>
          <input className="field" type="password" value={newPass} onChange={(e) => setNewPass(e.target.value)} />
        </div>
        {msg && <div className="text-sm text-emerald-400">{msg}</div>}
        {err && <div className="text-sm text-accent-400">{err}</div>}
        <Button type="submit" variant="primary" className="w-fit" loading={loading}>Сохранить</Button>
      </form>
    </Card>
  )
}

function UsersTab() {
  const { data, loading, reload } = useApi<PublicUser[]>(() => api.get('/users'), [])
  const { user: me } = useAuth()
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [role, setRole] = useState('user')
  const [msg, setMsg] = useState('')
  const [err, setErr] = useState('')

  const create = async (e: FormEvent) => {
    e.preventDefault()
    setMsg('')
    setErr('')
    try {
      await api.post('/users', { username: username.trim(), password, role })
      setUsername('')
      setPassword('')
      setRole('user')
      setMsg('Пользователь создан')
      reload()
    } catch (error) {
      setErr(error instanceof Error ? error.message : 'Ошибка')
    }
  }

  const setUserRole = async (id: number, role: string) => {
    try {
      await api.patch(`/users/${id}`, { role })
      reload()
    } catch {
      /* ignore */
    }
  }

  const resetPassword = async (id: number) => {
    const p = window.prompt('Новый пароль (минимум 6 символов)')
    if (!p || p.length < 6) return
    try {
      await api.post(`/users/${id}/reset-password`, { password: p })
      reload()
    } catch {
      /* ignore */
    }
  }

  const remove = async (id: number, name: string) => {
    if (!window.confirm(`Удалить пользователя «${name}»?`)) return
    try {
      await api.del(`/users/${id}`)
      reload()
    } catch {
      /* ignore */
    }
  }

  return (
    <Card title="Пользователи">
      <form onSubmit={create} className="flex flex-wrap items-end gap-3 mb-8">
        <div className="flex-1 min-w-[140px]">
          <label className="field-label">Имя</label>
          <input className="field" value={username} onChange={(e) => setUsername(e.target.value)} required />
        </div>
        <div className="flex-1 min-w-[140px]">
          <label className="field-label">Пароль</label>
          <input className="field" type="password" value={password} onChange={(e) => setPassword(e.target.value)} required minLength={6} />
        </div>
        <div>
          <label className="field-label">Роль</label>
          <select className="field" value={role} onChange={(e) => setRole(e.target.value)}>
            <option value="user">Пользователь</option>
            <option value="admin">Администратор</option>
          </select>
        </div>
        <Button type="submit" variant="primary">Создать</Button>
      </form>

      {msg && <div className="text-sm text-emerald-400 mb-4">{msg}</div>}
      {err && <div className="text-sm text-accent-400 mb-4">{err}</div>}

      {loading ? (
        <div className="flex justify-center py-8"><Spinner /></div>
      ) : !data?.length ? (
        <EmptyState title="Нет пользователей" />
      ) : (
        <div className="flex flex-col gap-2">
          {data.map((u) => (
            <div key={u.id} className="flex items-center gap-4 bg-white/[0.03] rounded-xl px-4 py-3">
              <Avatar name={u.username} size="sm" />
              <div className="flex-1 min-w-0">
                <div className="font-medium text-white truncate">
                  {u.username}
                  {u.id === me?.id && <span className="text-ink-400 text-xs ml-2">(это вы)</span>}
                </div>
                {u.email && <div className="text-xs text-ink-400 truncate">{u.email}</div>}
              </div>
              <select
                className="field !w-36 h-8 !py-0 text-xs"
                value={u.role}
                disabled={u.id === me?.id}
                onChange={(e) => setUserRole(u.id, e.target.value)}
              >
                <option value="user">Пользователь</option>
                <option value="admin">Администратор</option>
              </select>
              <Button variant="ghost" size="icon" onClick={() => resetPassword(u.id)} title="Сбросить пароль">
                <FiKey size={15} />
              </Button>
              {u.id !== me?.id && (
                <Button variant="danger" size="icon" onClick={() => remove(u.id, u.username)} title="Удалить">
                  <FiTrash2 size={15} />
                </Button>
              )}
            </div>
          ))}
        </div>
      )}
    </Card>
  )
}

function QbTab() {
  const { data, reload } = useApi<SettingsType>(() => api.get('/settings'), [])
  const [url, setUrl] = useState('')
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [pathMap, setPathMap] = useState('')
  const [cleanupDays, setCleanupDays] = useState('0')
  const [msg, setMsg] = useState('')
  const [loading, setLoading] = useState(false)

  /* eslint-disable react/set-state-in-effect */
  useEffect(() => {
    if (!data) return
    setUrl(data.qb_url)
    setUsername(data.qb_username)
    setPassword('')
    setPathMap(data.qb_path_map ?? '')
    setCleanupDays(String(data.import_cleanup_days ?? 0))
  }, [data])
  /* eslint-enable react/set-state-in-effect */

  const save = async (e: FormEvent) => {
    e.preventDefault()
    setMsg('')
    setLoading(true)
    try {
      const days = Number(cleanupDays)
      await api.put('/settings', {
        qb_url: url.trim(),
        qb_username: username.trim(),
        qb_password: password || undefined,
        qb_path_map: pathMap.trim(),
        import_cleanup_days: Number.isFinite(days) ? Math.min(365, Math.max(0, Math.trunc(days))) : 0,
      })
      setPassword('')
      setMsg('Настройки qBittorrent сохранены')
      reload()
    } catch (error) {
      setMsg(error instanceof Error ? error.message : 'Ошибка')
    } finally {
      setLoading(false)
    }
  }

  return (
    <Card title="qBittorrent">
      <p className="text-sm text-ink-400 mb-5">
        Параметры подключения к Web UI. Пароль хранится только на сервере и не передаётся в интерфейс.
      </p>
      <form onSubmit={save} className="flex flex-col gap-5 max-w-md">
        <div>
          <label className="field-label">URL Web UI</label>
          <input className="field" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="http://127.0.0.1:8080" />
        </div>
        <div>
          <label className="field-label">Пользователь</label>
          <input className="field" value={username} onChange={(e) => setUsername(e.target.value)} />
        </div>
        <div>
          <label className="field-label">
            Пароль {data?.qb_has_password ? '(настроен — оставьте пустым, чтобы не менять)' : ''}
          </label>
          <input className="field" type="password" value={password} onChange={(e) => setPassword(e.target.value)} />
        </div>
        <div>
          <label className="field-label">Соответствие путей загрузок</label>
          <input
            className="field"
            value={pathMap}
            onChange={(e) => setPathMap(e.target.value)}
            placeholder="/downloads=/app/data/downloads"
            aria-label="Соответствие путей загрузок"
          />
          <p className="text-xs text-ink-500 mt-1.5">
            Пары «путь в qBittorrent = путь в Zef», несколько через «;». Нужно, когда каталог загрузок
            смонтирован в контейнеры по-разному; оставьте пустым, если пути совпадают. Пустое поле
            отключает настроенное соответствие.
          </p>
        </div>
        <div>
          <label className="field-label">Хранить загрузку после импорта, дней</label>
          <input
            className="field"
            type="number"
            min={0}
            max={365}
            value={cleanupDays}
            onChange={(e) => setCleanupDays(e.target.value)}
            aria-label="Срок хранения загрузки после импорта"
          />
          <p className="text-xs text-ink-500 mt-1.5">
            Файлы импортированы в библиотеку копией — саму загрузку можно удалить, чтобы освободить
            место. 0 — никогда не удалять. Удаляются только торренты, добавленные через Zef, и только
            после успешного импорта. На странице «Загрузки» есть кнопка «Удалить сейчас».
          </p>
        </div>
        {msg && <div className="text-sm text-ink-300">{msg}</div>}
        <Button type="submit" variant="primary" className="w-fit" loading={loading}>Сохранить</Button>
      </form>
    </Card>
  )
}

function AmbientTab() {
  const { data, reload } = useApi<SettingsType>(() => api.get('/settings'), [])
  const [url, setUrl] = useState('')
  const [token, setToken] = useState('')
  const [msg, setMsg] = useState('')
  const [loading, setLoading] = useState(false)

  /* eslint-disable react/set-state-in-effect */
  useEffect(() => {
    if (!data) return
    setUrl(data.rgb_url || '')
    setToken('')
  }, [data])
  /* eslint-enable react/set-state-in-effect */

  const save = async (e: FormEvent) => {
    e.preventDefault()
    setMsg('')
    setLoading(true)
    try {
      await api.put('/settings', {
        rgb_url: url.trim(),
        rgb_token: token || undefined,
      })
      setToken('')
      setMsg('Настройки подсветки сохранены.')
      reload()
    } catch (error) {
      setMsg(error instanceof Error ? error.message : 'Ошибка')
    } finally {
      setLoading(false)
    }
  }

  return (
    <Card title="Ambient Light (RGB Controller)">
      <p className="text-sm text-ink-400 mb-5">
        Адрес и токен RGB Controller хранятся только на сервере и не передаются в интерфейс.
        Подсветка включается/выключается из плеера; здесь настраивается только соединение.
      </p>
      <form onSubmit={save} className="flex flex-col gap-5 max-w-md">
        <div>
          <label className="field-label">URL сервера RGB Controller</label>
          <input className="field" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="http://127.0.0.1:8787" />
        </div>
        <div>
          <label className="field-label">Токен {data?.rgb_has_token ? '(настроен — оставьте пустым, чтобы не менять)' : ''}</label>
          <input
            className="field"
            type="password"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            placeholder={data?.rgb_has_token ? '••••••••' : 'Опционально'}
          />
        </div>
        {msg && <div className="text-sm text-ink-300">{msg}</div>}
        <Button type="submit" variant="primary" className="w-fit" loading={loading}>Сохранить</Button>
      </form>
    </Card>
  )
}

function MediaTab() {
  const { data, reload } = useApi<SettingsType>(() => api.get('/settings'), [])
  const [concurrent, setConcurrent] = useState('')
  const [threads, setThreads] = useState('')
  const [enabled, setEnabled] = useState(true)
  const [resolution, setResolution] = useState('1080')
  const [mode, setMode] = useState<SettingsType['playback_mode']>('auto')
  const [preset, setPreset] = useState('veryfast')
  const [crf, setCrf] = useState('22')
  const [msg, setMsg] = useState('')
  const [cleaning, setCleaning] = useState(false)
  const [cleanMsg, setCleanMsg] = useState('')

  /* eslint-disable react/set-state-in-effect */
  useEffect(() => {
    if (!data) return
    setConcurrent(String(data.transcode_max_concurrent))
    setThreads(data.ffmpeg_threads ? String(data.ffmpeg_threads) : '')
    setEnabled(data.transcoding_enabled)
    setResolution(String(data.transcode_max_resolution))
    setMode(data.playback_mode)
    setPreset(data.ffmpeg_preset || 'veryfast')
    setCrf(data.ffmpeg_crf || '22')
  }, [data])
  /* eslint-enable react/set-state-in-effect */

  const save = async (e: FormEvent) => {
    e.preventDefault()
    setMsg('')
    try {
      await api.put('/settings', {
        transcode_max_concurrent: concurrent ? Number(concurrent) : undefined,
        ffmpeg_threads: threads ? Number(threads) : undefined,
        transcoding_enabled: enabled,
        transcode_max_resolution: Number(resolution),
        playback_mode: mode,
        ffmpeg_preset: preset,
        ffmpeg_crf: crf,
      })
      setMsg('Настройки сохранены и сразу применяются к новым запускам плеера.')
      reload()
    } catch (error) {
      setMsg(error instanceof Error ? error.message : 'Ошибка')
    }
  }

  const doCleanup = async (scope: 'full' | 'partial') => {
    const confirmMsg =
      scope === 'full'
        ? 'Полная очистка удалит всю медиатеку, историю загрузок, прогресс и файлы на диске. Пользователи и настройки останутся. Продолжить?'
        : 'Частичная очистка удалит медиатеку и файлы на диске, но сохранит историю загрузок и пользователей. Продолжить?'
    if (!window.confirm(confirmMsg)) return
    setCleaning(true)
    setCleanMsg('')
    try {
      await api.post('/system/cleanup', { scope })
      setCleanMsg('Хранилище очищено.')
      reload()
    } catch (error) {
      setCleanMsg(error instanceof Error ? error.message : 'Ошибка очистки')
    } finally {
      setCleaning(false)
    }
  }

  return (
    <>
      <Card title="Хранилище и транскодирование">
      <form onSubmit={save} className="flex flex-col gap-5 max-w-md">
        <div className="rounded-xl bg-white/[0.03] px-4 py-3">
          <div className="field-label">Корневой путь данных</div>
          <div className="text-sm text-white mt-1 break-all">{data?.storage_path || '…'}</div>
          <div className="text-xs text-ink-400 mt-1">Задаётся через DATA_DIR при запуске, чтобы база и медиа всегда находились в одной переносимой директории.</div>
        </div>

        <div className="rounded-xl bg-white/[0.03] px-4 py-3.5">
          <Toggle checked={enabled} onChange={setEnabled} label="Транскодирование" />
          <p className="text-xs text-ink-400 mt-2">
            Отключает и живое транскодирование, и подготовленные HLS-пакеты. Глобальный
            выключатель сервиса задаётся переменной <code className="text-ink-300">transcode</code> в .env.
          </p>
        </div>

        <div className="grid grid-cols-2 gap-4">
          <div>
            <label className="field-label">Макс. параллельных транскодирований</label>
            <input className="field" type="number" min={1} value={concurrent} onChange={(e) => setConcurrent(e.target.value)} />
          </div>
          <div>
            <label className="field-label">Максимальное разрешение</label>
            <select className="field" value={resolution} disabled={!enabled} onChange={(e) => setResolution(e.target.value)}>
              {[360, 480, 720, 1080, 2160].map((v) => <option key={v} value={v}>{v}p</option>)}
            </select>
          </div>
          <div>
            <label className="field-label">Потоки FFmpeg (необязательно)</label>
            <input className="field" type="number" min={1} value={threads} onChange={(e) => setThreads(e.target.value)} />
          </div>
          <div>
            <label className="field-label">Пресет x264</label>
            <select className="field" value={preset} onChange={(e) => setPreset(e.target.value)}>
              {['ultrafast', 'superfast', 'veryfast', 'faster', 'fast', 'medium', 'slow', 'slower', 'veryslow'].map((p) => (
                <option key={p} value={p}>{p}</option>
              ))}
            </select>
          </div>
          <div>
            <label className="field-label">CRF (0–51)</label>
            <input className="field" type="number" min={0} max={51} value={crf} onChange={(e) => setCrf(e.target.value)} />
          </div>
        </div>

        <div>
          <label className="field-label">Предпочтительный режим</label>
          <select className="field" value={mode} onChange={(e) => setMode(e.target.value as SettingsType['playback_mode'])}>
            <option value="auto">Автоматически</option>
            <option value="direct_play">Предпочитать Direct Play</option>
            <option value="transcode">Предпочитать транскодирование</option>
          </select>
          <p className="text-xs text-ink-400 mt-1.5">
            «Авто» использует отдельный сервис транскодирования, когда он включён и
            доступен; иначе — подготовленный HLS или Direct Play.
          </p>
        </div>

        {msg && <div className="text-sm text-ink-300">{msg}</div>}
        <Button type="submit" variant="primary" className="w-fit">Сохранить</Button>
      </form>
    </Card>

    <TranscoderCard />

    <Card title="Очистка хранилища">
      <p className="text-sm text-ink-400 mb-4">
        Удаляет медиатеку и файлы на диске (films/serials/posters/кэш транскодирования).
        Пользователи и настройки сохраняются.
      </p>
      <div className="flex gap-3 flex-wrap">
        <Button variant="danger" loading={cleaning} onClick={() => doCleanup('partial')}>
          Частичная очистка
        </Button>
        <Button variant="danger" loading={cleaning} onClick={() => doCleanup('full')}>
          Полная очистка
        </Button>
      </div>
      <p className="text-xs text-ink-500 mt-3">
        Частичная — очищает всё, кроме истории загрузок и пользователей. Полная — очищает всё, кроме пользователей.
      </p>
      {cleanMsg && <div className="text-sm text-ink-300 mt-3">{cleanMsg}</div>}
      </Card>
    </>
  )
}

function TranscoderCard() {
  const { data, reload } = useApi<TranscoderStatus>(() => api.get('/transcoder/status'), [])
  const [busy, setBusy] = useState<string | null>(null)
  const [msg, setMsg] = useState('')

  useEffect(() => {
    const timer = setInterval(reload, 5000)
    return () => clearInterval(timer)
  }, [reload])

  const stop = async (jobId: string) => {
    setBusy(jobId)
    setMsg('')
    try {
      await api.post(`/transcoder/sessions/${encodeURIComponent(jobId)}/stop`)
      setMsg('Транскодирование остановлено.')
      reload()
    } catch (e) {
      setMsg(e instanceof Error ? e.message : 'Ошибка')
    } finally {
      setBusy(null)
    }
  }

  const stopAll = async () => {
    setBusy('*')
    setMsg('')
    try {
      await api.post('/transcoder/sessions/stop')
      setMsg('Все сессии остановлены.')
      reload()
    } catch (e) {
      setMsg(e instanceof Error ? e.message : 'Ошибка')
    } finally {
      setBusy(null)
    }
  }

  const modeLabel: Record<string, string> = {
    disabled: 'выключено в .env (transcode=false)',
    local: 'локальный сервис',
    remote: 'удалённый сервис',
    misconfigured: 'настроено неверно',
  }

  return (
    <Card title="Сервис транскодирования">
      {!data ? (
        <div className="text-sm text-ink-400">Загрузка…</div>
      ) : (
        <>
          <div className="grid sm:grid-cols-2 gap-3">
            <Info label="Режим" value={modeLabel[data.mode] || data.mode} />
            <Info
              label="Доступность"
              value={
                data.mode === 'disabled'
                  ? '—'
                  : data.healthy
                    ? `доступен · ${data.active_jobs}/${data.max_jobs} сессий`
                    : `недоступен${data.health_detail ? ` · ${data.health_detail}` : ''}`
              }
              tone={data.mode !== 'disabled' && data.healthy ? 'ok' : data.mode === 'disabled' ? undefined : 'bad'}
            />
            <Info label="Адрес сервиса" value={data.base_url || '—'} />
            <Info label="Источник для сервиса" value={data.source_base_url} />
          </div>

          <div className="mt-5">
            <div className="flex items-center justify-between mb-2">
              <div className="field-label mb-0">Активные сессии</div>
              {data.sessions.length > 0 && (
                <Button variant="ghost" loading={busy === '*'} onClick={stopAll}>
                  Остановить все
                </Button>
              )}
            </div>
            {data.sessions.length === 0 ? (
              <div className="text-sm text-ink-400 bg-white/[0.03] rounded-xl px-4 py-3">
                Сейчас ничего не транскодируется.
              </div>
            ) : (
              <div className="flex flex-col gap-2">
                {data.sessions.map((session) => (
                  <div
                    key={session.job_id}
                    className="flex items-center gap-3 bg-white/[0.03] rounded-xl px-4 py-3"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="text-sm text-white truncate">{session.media_key}</div>
                      <div className="text-xs text-ink-400 mt-0.5">
                        {session.resolution} · аудио {session.audio_tracks} · субтитры{' '}
                        {session.subtitle_tracks} · простой {session.idle_seconds}с
                      </div>
                    </div>
                    <Button
                      variant="danger"
                      loading={busy === session.job_id}
                      onClick={() => stop(session.job_id)}
                    >
                      Остановить
                    </Button>
                  </div>
                ))}
              </div>
            )}
          </div>

          {msg && <div className="text-sm text-ink-300 mt-4">{msg}</div>}
          <p className="text-xs text-ink-500 mt-4">
            Сессии завершаются автоматически после 90 секунд без запросов плеера. Кнопки
            используются, когда нужно освободить CPU немедленно.
          </p>
        </>
      )}
    </Card>
  )
}

function Info({ label, value, tone }: { label: string; value: string; tone?: 'ok' | 'bad' }) {
  return (
    <div className="bg-white/[0.03] rounded-xl px-4 py-3">
      <div className="field-label">{label}</div>
      <div
        className={`text-sm mt-0.5 break-all ${
          tone === 'ok' ? 'text-emerald-300' : tone === 'bad' ? 'text-accent-400' : 'text-white'
        }`}
      >
        {value}
      </div>
    </div>
  )
}

function SystemTab() {
  const { data, loading } = useApi<SystemStatus>(() => api.get('/system/status'), [])

  if (loading) {
    return <div className="flex justify-center py-14"><Spinner /></div>
  }
  if (!data) {
    return <EmptyState title="Нет данных" />
  }

  const rows = [
    ['qBittorrent', data.qbittorrent.reachable ? `доступен (v${data.qbittorrent.version || ''})` : 'недоступен'],
    ['FFmpeg', data.ffmpeg_available ? 'доступен' : 'не найден'],
    ['FFprobe', data.ffprobe_available ? 'доступен' : 'не найден'],
    ['Путь хранилища', data.data_dir],
    ['Фильмы', String(data.counts.films)],
    ['Сериалы', String(data.counts.series)],
    ['Эпизоды', String(data.counts.episodes)],
    ['Пользователи', String(data.counts.users)],
  ]

  return (
    <Card title="Состояние сервисов">
      <div className="grid sm:grid-cols-2 gap-3">
        {rows.map(([k, v]) => (
          <div key={k} className="bg-white/[0.03] rounded-xl px-4 py-3">
            <div className="field-label">{k}</div>
            <div className="text-sm text-white mt-0.5 break-all">{v}</div>
          </div>
        ))}
      </div>
      {!data.qbittorrent.reachable && (
        <div className="text-sm text-accent-400 mt-4 bg-accent-500/10 border border-accent-500/25 rounded-xl px-4 py-3">
          qBittorrent недоступен. Проверьте настройки на вкладке «qBittorrent».
        </div>
      )}
    </Card>
  )
}
