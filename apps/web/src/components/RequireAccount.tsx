import { useEffect, useState, type ReactNode } from 'react'
import { Link, Navigate, useLocation, useNavigate } from 'react-router-dom'
import { apiFetch, ApiError, AUTH_FAILURE_EVENT, type AuthFailure } from '../api'
import { clearCachedAccount, getCachedAccount, setCachedAccount, type CachedAccount } from '../auth/accountCache'

type Account = CachedAccount
type AccountResponse = { user: Account }
type Access = 'admin' | 'member' | 'any' | 'onboarding' | 'pending'
type SessionState =
  | { kind: 'loading' }
  | { kind: 'signed-out' }
  | { kind: 'denied'; message: string }
  | { kind: 'error' }
  | { kind: 'ready'; account: Account }

export function RouteSkeleton() {
  return (
    <main aria-busy="true" aria-label="Loading workspace" className="route-skeleton" role="status">
      <div className="skeleton-topbar">
        <span className="skeleton-block skeleton-logo" />
        <div className="skeleton-nav">
          <span className="skeleton-block skeleton-pill" />
          <span className="skeleton-block skeleton-pill" />
          <span className="skeleton-block skeleton-pill" />
        </div>
      </div>
      <div className="skeleton-content">
        <span className="skeleton-block skeleton-eyebrow" />
        <span className="skeleton-block skeleton-title" />
        <div className="skeleton-grid">
          <span className="skeleton-block skeleton-card" />
          <span className="skeleton-block skeleton-card" />
          <span className="skeleton-block skeleton-card" />
        </div>
      </div>
    </main>
  )
}

export function RequireAccount({ access, children }: { access: Access; children: ReactNode }) {
  const location = useLocation()
  const navigate = useNavigate()
  const [session, setSession] = useState<SessionState>(() => {
    const cached = getCachedAccount()
    return cached ? { kind: 'ready', account: cached.account } : { kind: 'loading' }
  })
  const [attempt, setAttempt] = useState(0)

  useEffect(() => {
    let active = true
    const handleAuthFailure = (event: Event) => {
      clearCachedAccount()
      const failure = (event as CustomEvent<AuthFailure>).detail
      if (failure.status === 401) {
        navigate('/login', { replace: true, state: { from: location } })
      } else if (failure.code === 'ACCOUNT_PENDING' || failure.code === 'ACCOUNT_REJECTED') {
        navigate('/pending', { replace: true })
      } else {
        navigate('/login?access=denied', { replace: true })
      }
    }

    window.addEventListener(AUTH_FAILURE_EVENT, handleAuthFailure)
    const cached = getCachedAccount()
    if (cached && attempt === 0) {
      setSession({ kind: 'ready', account: cached.account })
      if (cached.isFresh) {
        return () => {
          active = false
          window.removeEventListener(AUTH_FAILURE_EVENT, handleAuthFailure)
        }
      }
    } else if (!cached) {
      setSession({ kind: 'loading' })
    }

    void apiFetch<AccountResponse>('/auth/me')
      .then(({ user }) => {
        setCachedAccount(user)
        if (active) setSession({ kind: 'ready', account: user })
      })
      .catch((error: unknown) => {
        if (!active) return
        if (error instanceof ApiError && error.status === 401) {
          clearCachedAccount()
          setSession({ kind: 'signed-out' })
        } else if (error instanceof ApiError && error.status === 403) {
          clearCachedAccount()
          setSession({ kind: 'denied', message: error.message })
        } else if (!cached) {
          setSession({ kind: 'error' })
        }
      })

    return () => {
      active = false
      window.removeEventListener(AUTH_FAILURE_EVENT, handleAuthFailure)
    }
  }, [access, attempt, navigate])

  if (session.kind === 'loading') {
    return <RouteSkeleton />
  }
  if (session.kind === 'signed-out') {
    return <Navigate to="/login" replace state={{ from: location }} />
  }
  if (session.kind === 'denied') {
    return <AccessMessage message={session.message} />
  }
  if (session.kind === 'error') {
    return <AccessMessage message="We could not verify your account. Check your connection and try again." onRetry={() => setAttempt((value) => value + 1)} />
  }

  if (session.account.accountStatus === 'ONBOARDING') {
    return access === 'onboarding' ? <>{children}</> : <Navigate to="/onboarding" replace />
  }
  if (session.account.accountStatus === 'PENDING_APPROVAL') {
    return access === 'pending' ? <>{children}</> : <Navigate to="/pending" replace />
  }
  if (session.account.accountStatus === 'REJECTED') {
    return access === 'pending' || access === 'onboarding' ? <>{children}</> : <Navigate to="/pending" replace />
  }
  if (session.account.accountStatus !== 'ACTIVE') return <Navigate to="/login?access=denied" replace />
  if (access === 'onboarding' || access === 'pending') {
    const destination = session.account.role === 'ADMIN' ? '/admin' : session.account.memberId ? '/my' : '/profile'
    return <Navigate to={destination} replace />
  }
  if (access === 'admin' && session.account.role !== 'ADMIN') return <Navigate to={session.account.memberId ? '/my' : '/profile'} replace />
  if (access === 'member' && session.account.role === 'ADMIN') return <Navigate to="/admin" replace />
  if (access === 'member' && !session.account.memberId) {
    return <AccessMessage message="This account is not linked to a member profile. Ask a lab administrator to link your account." />
  }

  return <>{children}</>
}

function AccessMessage({ message, onRetry }: { message: string; onRetry?: () => void }) {
  return (
    <main className="auth-page">
      <section className="auth-card" aria-labelledby="access-message-title">
        <div className="eyebrow">ACCOUNT ACCESS</div>
        <h1 id="access-message-title">We couldn’t open this page.</h1>
        <p className="auth-intro" role="alert">{message}</p>
        <div className="auth-form">
          {onRetry && <button className="primary-button" onClick={onRetry} type="button">Try again</button>}
          <Link className="quiet-button" to="/login">Sign in</Link>
          <Link className="quiet-button" to="/">Return home</Link>
        </div>
      </section>
    </main>
  )
}
