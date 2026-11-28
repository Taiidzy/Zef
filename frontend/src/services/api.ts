const CSRF_KEY = 'zef_csrf'

let csrf = ''
try {
  csrf = sessionStorage.getItem(CSRF_KEY) || ''
} catch {
  csrf = ''
}

export function setCsrf(token: string | null) {
  csrf = token || ''
  try {
    if (token) sessionStorage.setItem(CSRF_KEY, token)
    else sessionStorage.removeItem(CSRF_KEY)
  } catch {
    /* ignore */
  }
}

export function getCsrf() {
  return csrf
}

type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'

interface Options {
  method?: Method
  body?: unknown
  headers?: Record<string, string>
}

export class ApiError extends Error {
  status: number
  constructor(message: string, status: number) {
    super(message)
    this.status = status
  }
}

async function request<T>(path: string, opts: Options = {}): Promise<T> {
  const { method = 'GET', body, headers = {} } = opts
  const h: Record<string, string> = { ...headers }

  let payload: BodyInit | undefined
  if (body instanceof FormData || body instanceof Blob) {
    payload = body
  } else if (body !== undefined) {
    h['Content-Type'] = 'application/json'
    payload = JSON.stringify(body)
  }

  if (method !== 'GET' && csrf) {
    h['X-CSRF-Token'] = csrf
  }

  let res: Response
  try {
    res = await fetch('/api' + path, {
      method,
      headers: h,
      body: payload,
      credentials: 'same-origin',
    })
  } catch {
    throw new ApiError('Не удалось связаться с сервером', 0)
  }

  const ct = res.headers.get('content-type') || ''
  let data: unknown
  if (ct.includes('application/json')) {
    data = await res.json().catch(() => null)
  } else {
    data = await res.text().catch(() => '')
  }

  if (!res.ok) {
    const msg =
      data && typeof data === 'object' && 'error' in (data as Record<string, unknown>)
        ? String((data as Record<string, unknown>).error)
        : typeof data === 'string'
          ? data
          : res.statusText
    throw new ApiError(msg, res.status)
  }

  return data as T
}

export const api = {
  get: <T>(path: string) => request<T>(path),
  post: <T>(path: string, body?: unknown) => request<T>(path, { method: 'POST', body }),
  put: <T>(path: string, body?: unknown) => request<T>(path, { method: 'PUT', body }),
  patch: <T>(path: string, body?: unknown) => request<T>(path, { method: 'PATCH', body }),
  del: <T>(path: string, body?: unknown) => request<T>(path, { method: 'DELETE', body }),
}

/**
 * Fire-and-forget POST used on page unload. `navigator.sendBeacon` cannot set
 * headers, so the CSRF token would be missing and the backend would answer
 * 403 — `fetch(..., { keepalive: true })` carries the header and is still
 * sent after the document goes away.
 */
export function postKeepalive(path: string, body: unknown) {
  const headers: Record<string, string> = { 'Content-Type': 'application/json' }
  if (csrf) headers['X-CSRF-Token'] = csrf
  const init: RequestInit = {
    method: 'POST',
    headers,
    body: JSON.stringify(body),
    credentials: 'same-origin',
    keepalive: true,
  }
  try {
    void fetch('/api' + path, init).catch(() => {
      /* page is closing; nothing useful left to do */
    })
  } catch {
    /* ignore */
  }
}
