import { useState, type FormEvent } from 'react'
import { Link, useSearchParams } from 'react-router-dom'
import { apiFetch, ApiError } from '../../api'
import { AuthShell, oauthErrorMessage } from './Login'

export default function Register() {
  const [search] = useSearchParams()
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [notice, setNotice] = useState('')
  const [error, setError] = useState('')
  const [oauthError, setOauthError] = useState(() => oauthErrorMessage(search.get('oauthError')))

  async function submit(event: FormEvent) {
    event.preventDefault()
    setError('')
    setOauthError('')
    try {
      await apiFetch('/auth/register', { method: 'POST', body: JSON.stringify({ email, password }) })
      setNotice('Check your inbox for a verification link. It is valid for 15 minutes.')
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Could not reach the server.')
    }
  }

  return (
    <AuthShell eyebrow="CREATE ACCOUNT" title="Join the lab." intro="Use your campus email or a Rishihood subdomain address. We’ll email a verification link before onboarding.">
      <form className="auth-form" onSubmit={submit}>
        <label>Email address<input type="email" autoComplete="email" required value={email} onChange={(event) => setEmail(event.target.value)} /><span className="field-hint">Allowed: @nst.rishihood.edu.in and subdomains of @rishihood.edu.in.</span></label>
        <label>Password<input type="password" autoComplete="new-password" minLength={8} required value={password} onChange={(event) => setPassword(event.target.value)} /><span className="field-hint">Use at least 8 characters.</span></label>
        <button className="primary-button" type="submit">Create account <span aria-hidden="true">→</span></button>
      </form>
      <a className="quiet-button google-sign-in" href="/api/auth/google/start?from=register">Continue with Google</a>
      {notice && <p className="form-notice" role="status">{notice}</p>}
      {oauthError && <p className="form-error" role="alert">{oauthError}</p>}
      {error && <p className="form-error" role="alert">{error}</p>}
      <p className="auth-footnote">Already registered? <Link to="/login">Sign in</Link></p>
    </AuthShell>
  )
}
