import { clearCachedAccount } from './auth/accountCache'

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message)
    this.name = 'ApiError'
  }
}

export const AUTH_FAILURE_EVENT = 'newtonbotics:auth-failure'
export type AuthFailure = { status: number; code: string }

type ErrorEnvelope = { error?: { code?: string; message?: string } }

export async function apiFetch<T>(path: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers)
  headers.set('X-Requested-With', 'fetch')
  headers.set('Accept', 'application/json')
  const isFormData = typeof FormData !== 'undefined' && init.body instanceof FormData
  if (init.body && !isFormData && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json')
  }

  if (['/auth/logout', '/auth/login', '/auth/passkey/login/finish', '/auth/magic-link/redeem', '/auth/verify-email']
    .some((authPath) => path === authPath || path === `/api${authPath}`)) {
    clearCachedAccount()
  }
  const response = await fetch(path.startsWith('/api/') ? path : `/api${path}`, {
    ...init,
    headers,
    credentials: 'include',
  })
  const body = (await response.json().catch(() => ({}))) as T & ErrorEnvelope
  if (!response.ok) {
    const error = new ApiError(
      response.status,
      body.error?.code ?? 'REQUEST_FAILED',
      body.error?.message ?? 'The request could not be completed.',
    )
    const sessionFailure = error.code === 'UNAUTHENTICATED'
      || (error.status === 403 && ['ACCOUNT_PENDING', 'ACCOUNT_REJECTED', 'FORBIDDEN'].includes(error.code))
    const authProfileRequest = path === '/auth/me' || path === '/api/auth/me'
    if (path === '/auth/logout' || path === '/api/auth/logout') {
      clearCachedAccount()
    }
    if (sessionFailure && !authProfileRequest && typeof window !== 'undefined') {
      clearCachedAccount()
      window.dispatchEvent(new CustomEvent<AuthFailure>(AUTH_FAILURE_EVENT, {
        detail: { status: error.status, code: error.code },
      }))
    }
    throw error
  }
  return body as T
}
