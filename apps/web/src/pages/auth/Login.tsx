import { useRef, useState, type FormEvent, type ReactNode } from 'react'
import { Link, useLocation, useNavigate, useSearchParams } from 'react-router-dom'
import { startAuthentication } from '@simplewebauthn/browser'
import { apiFetch, ApiError } from '../../api'
import { unwrapPublicKeyOptions } from '../../auth/webauthn'
import '../../theme.css'

export default function Login() {
  const navigate = useNavigate()
  const location = useLocation()
  const [search] = useSearchParams()
  const [email, setEmail] = useState('')
  const emailInputRef = useRef<HTMLInputElement>(null)
  const [password, setPassword] = useState('')
  const [notice, setNotice] = useState('')
  const [error, setError] = useState('')
  const [oauthError, setOauthError] = useState(() => oauthErrorMessage(search.get('oauthError')))
  const [accessDenied, setAccessDenied] = useState(search.get('access') === 'denied')
  const returnTo = returnRoute(location.state)

  async function signIn(event: FormEvent) {
    event.preventDefault()
    setError('')
    setNotice('')
    setOauthError('')
    setAccessDenied(false)
    try {
      const result = await apiFetch<{ user: { accountStatus: string; role: string; memberId: string | null } }>('/auth/login', { method: 'POST', body: JSON.stringify({ email, password }) })
      navigateForAccount(result.user.accountStatus, result.user.role, navigate, returnTo, result.user.memberId)
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Could not reach the server.')
    }
  }

  function requireEmail() {
    const trimmed = email.trim()
    if (trimmed) return trimmed
    setNotice('')
    setOauthError('')
    setAccessDenied(false)
    setError('Enter your email address first.')
    emailInputRef.current?.focus()
    return null
  }

  async function requestMagicLink(event: FormEvent) {
    event.preventDefault()
    const trimmedEmail = requireEmail()
    if (!trimmedEmail) return
    setError('')
    setOauthError('')
    setAccessDenied(false)
    try {
      await apiFetch('/auth/magic-link', { method: 'POST', body: JSON.stringify({ email: trimmedEmail }) })
      setNotice('If this email can sign in, a link is on its way.')
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Could not reach the server.')
    }
  }

  async function signInWithPasskey() {
    const trimmedEmail = requireEmail()
    if (!trimmedEmail) return
    setError('')
    setNotice('')
    setOauthError('')
    setAccessDenied(false)
    try {
      const start = await apiFetch<{ ceremonyId: string; challenge: object }>('/auth/passkey/login/start', {
        method: 'POST',
        body: JSON.stringify({ email: trimmedEmail }),
      })
      const credential = await startAuthentication({
        optionsJSON: unwrapPublicKeyOptions(start.challenge) as Parameters<typeof startAuthentication>[0]['optionsJSON'],
      })
      await apiFetch('/auth/passkey/login/finish', {
        method: 'POST',
        body: JSON.stringify({ ceremonyId: start.ceremonyId, credential }),
      })
      const result = await apiFetch<{ user: { accountStatus: string; role: string; memberId: string | null } }>('/auth/me')
      navigateForAccount(result.user.accountStatus, result.user.role, navigate, returnTo, result.user.memberId)
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Passkey sign-in was cancelled or could not be completed.')
    }
  }

  return (
    <AuthShell eyebrow="ACCOUNT ACCESS" title="Welcome back." intro="Sign in to your lab workspace. Members and admins are sent to the tools available for their account.">
      <form className="auth-form" onSubmit={signIn}>
        <label>Email address<input ref={emailInputRef} type="email" autoComplete="email" required value={email} onChange={(event) => setEmail(event.target.value)} /></label>
        <label>Password<input type="password" autoComplete="current-password" required value={password} onChange={(event) => setPassword(event.target.value)} /></label>
        <button className="primary-button" type="submit">Sign in <span aria-hidden="true">→</span></button>
      </form>
      <form className="magic-form" onSubmit={requestMagicLink}>
        <button className="quiet-button" type="submit">Email me a sign-in link</button>
      </form>
      <button className="quiet-button" type="button" onClick={signInWithPasskey}>Sign in with a passkey</button>
      <a className="quiet-button google-sign-in" href="/api/auth/google/start">Continue with Google</a>
      {notice && <p className="form-notice" role="status">{notice}</p>}
      {oauthError && <p className="form-error" role="alert">{oauthError}</p>}
      {accessDenied && <p className="form-error" role="alert">This account does not have access to that page.</p>}
      {error && <p className="form-error" role="alert">{error}</p>}
      <p className="auth-footnote">New to NewtonBotics? <Link to="/register">Create an account</Link></p>
      <p className="auth-footnote"><Link to="/auth/reset-password">Forgot your password?</Link></p>
    </AuthShell>
  )
}

export function navigateForAccount(
  accountStatus: string,
  role: string,
  navigate: ReturnType<typeof useNavigate>,
  returnTo?: string,
  memberId?: string | null,
) {
  if (accountStatus === 'ACTIVE') {
    const defaultPath = role === 'ADMIN' ? '/admin' : memberId ? '/my' : '/profile'
    const pathIsAdmin = returnTo === '/admin' || returnTo?.startsWith('/admin/')
    const pathNeedsMember = ['/my', '/browse', '/review', '/returns', '/requests', '/issues'].some((path) => returnTo === path || returnTo?.startsWith(`${path}/`))
    const safeReturn = returnTo && returnTo.startsWith('/') && !returnTo.startsWith('//')
      && !returnTo.startsWith('/auth/') && !returnTo.startsWith('/login')
      && (role === 'ADMIN'
        ? pathIsAdmin || returnTo === '/profile'
        : memberId ? !pathIsAdmin : !pathIsAdmin && !pathNeedsMember && returnTo === '/profile')
      ? returnTo
      : defaultPath
    navigate(safeReturn, { replace: true })
  } else if (accountStatus === 'ONBOARDING') {
    navigate('/onboarding', { replace: true })
  } else if (accountStatus === 'PENDING_APPROVAL' || accountStatus === 'REJECTED') {
    navigate('/pending', { replace: true })
  }
}

function returnRoute(state: unknown): string | undefined {
  if (!state || typeof state !== 'object' || !('from' in state)) return undefined
  const from = (state as { from?: { pathname?: string; search?: string; hash?: string } }).from
  if (!from?.pathname) return undefined
  return `${from.pathname}${from.search ?? ''}${from.hash ?? ''}`
}

export function oauthErrorMessage(code: string | null) {
  switch (code) {
    case 'OAUTH_DENIED': return 'Google sign-in was cancelled. Try again or choose another sign-in method.'
    case 'EMAIL_UNVERIFIED': return 'Google did not verify this email address. Try another sign-in method.'
    case 'EMAIL_DOMAIN_NOT_ALLOWED': return 'Use your @nst.rishihood.edu.in email or an address on a Rishihood subdomain.'
    case 'ACCOUNT_PENDING': return 'This account is waiting for administrator action. Contact a lab administrator.'
    case 'STATE_CONFLICT': return 'This Google account is linked to another NewtonBotics account.'
    case 'INVALID_TOKEN': return 'Google sign-in could not be verified. Start the sign-in again.'
    case null: return ''
    default: return 'Google sign-in could not be completed. Try again or choose another sign-in method.'
  }
}

export function AuthShell({ eyebrow, title, intro, children }: { eyebrow: string; title: string; intro: string; children: ReactNode }) {
  return (
    <main className="auth-page">
      <a className="skip-link" href="#auth-content">Skip to main content</a>
      <Link className="auth-brand" to="/"><img alt="NewtonBotics" className="brand-logo-img" src="/newtonbotics-logo.png" /></Link>
      <section className="auth-card" id="auth-content" tabIndex={-1}>
        <div className="eyebrow">{eyebrow}</div>
        <h1>{title}</h1>
        <p className="auth-intro">{intro}</p>
        {children}
      </section>
    </main>
  )
}
