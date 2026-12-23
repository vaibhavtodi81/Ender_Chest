import { useEffect, useState, type FormEvent } from 'react'
import { useNavigate } from 'react-router-dom'
import { apiFetch } from '../../api'

type SettingsData = { defaultLoanDays: number }
type AdminUser = { id: string; email: string; name: string; role: 'ADMIN' | 'MEMBER'; accountStatus: string; createdAt: string }
type SessionInfo = { id: string; device: string; userAgent: string; ip: string; createdAt: string; lastSeenAt: string; current: boolean }

export default function Settings() {
  const navigate = useNavigate()
  const [settings, setSettings] = useState<SettingsData | null>(null)
  const [users, setUsers] = useState<AdminUser[]>([])
  const [sessions, setSessions] = useState<SessionInfo[]>([])
  const [defaultLoanDays, setDefaultLoanDays] = useState('14')
  const [email, setEmail] = useState('')
  const [name, setName] = useState('')
  const [role, setRole] = useState<'ADMIN' | 'MEMBER'>('MEMBER')
  const [roleDrafts, setRoleDrafts] = useState<Record<string, 'ADMIN' | 'MEMBER'>>({})
  const [testEmail, setTestEmail] = useState('')
  const [message, setMessage] = useState('')
  const [error, setError] = useState('')

  async function load() {
    try {
      const [current, accountList, sessionList] = await Promise.all([
        apiFetch<SettingsData>('/admin/settings'),
        apiFetch<{ users: AdminUser[] }>('/admin/users'),
        apiFetch<{ sessions: SessionInfo[] }>('/auth/sessions'),
      ])
      setSettings(current)
      setDefaultLoanDays(String(current.defaultLoanDays))
      setUsers(accountList.users)
      setSessions(sessionList.sessions)
      setError('')
    } catch {
      setError('Settings could not be loaded. Check your admin session and try again.')
    }
  }

  useEffect(() => { void load() }, [])

  async function saveSettings(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    try {
      const updated = await apiFetch<SettingsData>('/admin/settings', {
        method: 'PATCH',
        body: JSON.stringify({ defaultLoanDays: Number(defaultLoanDays) }),
      })
      setSettings(updated)
      setMessage('Settings saved.')
      setError('')
    } catch {
      setError('Loan days must be between 1 and 365.')
    }
  }

  async function inviteUser(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    try {
      await apiFetch('/admin/users', { method: 'POST', body: JSON.stringify({ email, name, role }) })
      setMessage(`Invitation sent to ${email}.`)
      setEmail('')
      setName('')
      await load()
    } catch {
      setError('Invitation could not be sent. Check the address and try again.')
    }
  }

  async function sendTestEmail(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    try {
      await apiFetch('/admin/test-email', { method: 'POST', body: JSON.stringify({ to: testEmail }) })
      setMessage(`Test email sent to ${testEmail}.`)
      setError('')
    } catch {
      setError('The test email could not be sent.')
    }
  }

  async function userAction(user: AdminUser, action: 'resend' | 'cancel' | 'disable') {
    try {
      if (action === 'disable' && !window.confirm(`Disable ${user.name || user.email}?`)) return
      if (action === 'disable') {
        await apiFetch(`/admin/users/${user.id}`, { method: 'PATCH', body: JSON.stringify({ disabled: true }) })
      } else {
        await apiFetch(`/admin/users/${user.id}/invite/${action}`, { method: 'POST', body: '{}' })
      }
      setMessage(action === 'resend' ? `Invitation resent to ${user.email}.` : action === 'cancel' ? `Invitation cancelled for ${user.email}.` : `Account disabled for ${user.email}.`)
      await load()
    } catch {
      setError(`Could not ${action} this account.`)
    }
  }

  async function revokeSession(session: SessionInfo) {
    try {
      const result = await apiFetch<{ ok: boolean; revokedCurrent: boolean }>(`/auth/sessions/${encodeURIComponent(session.id)}`, {
        method: 'DELETE',
      })
      if (result.revokedCurrent) {
        navigate('/login', { replace: true })
        return
      }
      setMessage(`Signed out of ${session.device}.`)
      setError('')
      await load()
    } catch {
      setError('Could not sign out of that device.')
    }
  }

  async function revokeOtherSessions() {
    try {
      await apiFetch('/auth/sessions/revoke-others', { method: 'POST', body: '{}' })
      setMessage('Signed out of all other devices.')
      setError('')
      await load()
    } catch {
      setError('Could not sign out of other devices.')
    }
  }

  async function saveRole(user: AdminUser) {
    const nextRole = roleDrafts[user.id] ?? user.role
    try {
      await apiFetch(`/admin/users/${user.id}`, { method: 'PATCH', body: JSON.stringify({ role: nextRole }) })
      setMessage(`${user.name || user.email} is now ${nextRole === 'ADMIN' ? 'an administrator' : 'a member'}.`)
      await load()
    } catch {
      setError(`Could not change the role for ${user.email}.`)
    }
  }

  return (
    <>
      <header className="admin-page-head"><div><div className="admin-eyebrow">WORKSPACE CONTROL</div><h1>Settings</h1><p>Manage borrowing defaults, authorized users, and email delivery.</p></div></header>
      {message && <div className="admin-message" role="status">{message}</div>}
      {error && <div className="admin-message error" role="alert">{error}</div>}
      <section className="admin-grid two">
        <div className="admin-card">
          <h2>Lab defaults</h2>
          <p className="admin-muted">These values are used by checkout flows.</p>
          <form className="admin-form admin-settings-form" onSubmit={saveSettings}>
            <label>Default loan days<input max="365" min="1" required type="number" value={defaultLoanDays} onChange={(event) => setDefaultLoanDays(event.target.value)} /></label>
            <button className="admin-button primary" type="submit">Save settings</button>
            {settings && <span className="admin-muted">Current settings were last loaded from the server.</span>}
          </form>
        </div>
        <div className="admin-card">
          <h2>Send a test email</h2>
          <p className="admin-muted">Check that the lab email service can deliver messages.</p>
          <form className="admin-form admin-settings-form" onSubmit={sendTestEmail}>
            <label>Recipient email<input autoComplete="email" required type="email" value={testEmail} onChange={(event) => setTestEmail(event.target.value)} /></label>
            <button className="admin-button primary" type="submit">Send test email</button>
          </form>
        </div>
      </section>

      <section className="admin-grid two admin-user-settings">
        <div className="admin-card">
          <h2>Invite an administrator or member</h2>
          <p className="admin-muted">The invitation link is single-use and expires after 24 hours.</p>
          <form className="admin-form" onSubmit={inviteUser}>
            <label>Name<input autoComplete="name" maxLength={120} required value={name} onChange={(event) => setName(event.target.value)} /></label>
            <label>Email<input autoComplete="email" required type="email" value={email} onChange={(event) => setEmail(event.target.value)} /></label>
            <label>Role<select value={role} onChange={(event) => setRole(event.target.value as 'ADMIN' | 'MEMBER')}><option value="MEMBER">Member</option><option value="ADMIN">Administrator</option></select></label>
            <button className="admin-button primary" type="submit">Send invitation</button>
          </form>
        </div>
        <div className="admin-card">
          <h2>Admin and member accounts</h2>
          {users.length === 0 ? <p className="admin-muted">No admin or member accounts found.</p> : <div className="admin-table-wrap"><table className="admin-table"><thead><tr><th>Name</th><th>Role</th><th>Status</th><th>Actions</th></tr></thead><tbody>
            {users.map((user) => <tr key={user.id}><td><strong>{user.name}</strong><span className="admin-cell-subtitle">{user.email}</span></td><td><div className="admin-role-control"><select aria-label={`Role for ${user.email}`} value={roleDrafts[user.id] ?? user.role} onChange={(event) => setRoleDrafts({ ...roleDrafts, [user.id]: event.target.value as 'ADMIN' | 'MEMBER' })}><option value="MEMBER">MEMBER</option><option value="ADMIN">ADMIN</option></select><button className="admin-button compact-admin-button" onClick={() => void saveRole(user)} type="button">Save</button></div></td><td><span className={user.accountStatus === 'ACTIVE' ? 'admin-pill' : 'admin-pill warning'}>{user.accountStatus}</span></td><td><div className="admin-row-actions">{user.accountStatus === 'INVITED' && <><button className="admin-button compact-admin-button" onClick={() => void userAction(user, 'resend')} type="button">Resend</button><button className="admin-button compact-admin-button danger" onClick={() => void userAction(user, 'cancel')} type="button">Cancel</button></>}{user.accountStatus === 'ACTIVE' && <button className="admin-button compact-admin-button danger" onClick={() => void userAction(user, 'disable')} type="button">Disable</button>}</div></td></tr>)}
          </tbody></table></div>}
        </div>
      </section>

      <section className="admin-card sessions-card">
        <div className="admin-section-heading">
          <div><h2>Where your account is logged in</h2><p className="admin-muted">Active sessions for your account across browsers and devices.</p></div>
          {sessions.some((session) => !session.current) && (
            <button className="admin-button" onClick={() => void revokeOtherSessions()} type="button">Sign out all other devices</button>
          )}
        </div>
        {sessions.length === 0 ? <p className="admin-muted">No active sessions found.</p> : <div className="admin-table-wrap"><table className="admin-table"><thead><tr><th>Device</th><th>IP address</th><th>Signed in</th><th>Last active</th><th>Action</th></tr></thead><tbody>
          {sessions.map((session) => <tr key={session.id}><td><strong>{session.device}</strong>{session.current && <span className="admin-cell-subtitle">This device</span>}</td><td>{session.ip && session.ip !== 'unknown' ? session.ip : '—'}</td><td>{new Date(session.createdAt).toLocaleString()}</td><td>{new Date(session.lastSeenAt).toLocaleString()}</td><td><button className="admin-button compact-admin-button danger" onClick={() => void revokeSession(session)} type="button">{session.current ? 'Sign out' : 'Log out'}</button></td></tr>)}
        </tbody></table></div>}
      </section>
    </>
  )
}
