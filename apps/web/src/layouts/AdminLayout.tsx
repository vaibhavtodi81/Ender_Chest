import type { ReactNode } from 'react'
import { NavLink, Outlet, useNavigate } from 'react-router-dom'
import { LogoMark } from '../components/LogoMark'
import { ThemeToggle } from '../components/ThemeToggle'
import { apiFetch } from '../api'
import '../theme.css'

const links = [
  { label: 'Overview', to: '/admin', end: true, icon: 'M3 3h5v5H3zM12 3h5v5h-5zM3 12h5v5H3zM12 12h5v5h-5z' },
  { label: 'Inventory', to: '/admin/inventory', icon: 'M3 5.5 10 2l7 3.5v9L10 18l-7-3.5zM3 5.5l7 3.5 7-3.5M10 9v9' },
  { label: 'Members', to: '/admin/members', icon: 'M12.5 16.5v-1.2a3.3 3.3 0 0 0-3.3-3.3H6.3A3.3 3.3 0 0 0 3 15.3v1.2M7.8 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM13 3.3a3 3 0 0 1 0 5.8M15.2 12a3.2 3.2 0 0 1 2.8 3.2v1.3' },
  { label: 'Requests', to: '/admin/requests', icon: 'M5 3h10v14H5zM8 6h4M8 9h4M8 12h2M3 5v12h10' },
  { label: 'Returns', to: '/admin/returns', icon: 'M4 7h11l-3-3M16 13H5l3 3M15 7l2-3M5 13l-2 3' },
  { label: 'Overdue', to: '/admin/overdue', icon: 'M10 2.5a7.5 7.5 0 1 0 0 15 7.5 7.5 0 0 0 0-15ZM10 5v5l3 2' },
  { label: 'Reports', to: '/admin/reports', icon: 'M3 3h14v14H3zM6 12l2-2 2 2 4-4M6 14h8' },
  { label: 'Transactions', to: '/admin/transactions', icon: 'M4 4h12M4 8h8M4 12h12M4 16h7M14 7l2 1-2 1' },
  { label: 'Reconciliation', to: '/admin/reconciliation', icon: 'M10 2.5a7.5 7.5 0 1 0 0 15 7.5 7.5 0 0 0 0-15ZM6 10l2.5 2.5L14 7' },
  { label: 'Settings', to: '/admin/settings', icon: 'M10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M15.3 4.7l-1.4 1.4M6.1 13.9l-1.4 1.4M13.3 10a3.3 3.3 0 1 1-6.6 0 3.3 3.3 0 0 1 6.6 0Z' },
]

function AdminNavIcon({ path }: { path: string }) {
  return <svg aria-hidden="true" className="admin-nav-icon" focusable="false" viewBox="0 0 20 20"><path d={path} /></svg>
}

export function AdminLayout({ children }: { children?: ReactNode }) {
  const navigate = useNavigate()

  async function signOut() {
    try {
      await apiFetch('/auth/logout', { method: 'POST', body: '{}' })
      navigate('/login', { replace: true })
    } catch {
      window.alert('Your admin session could not be cleared. Check the connection, then try again.')
    }
  }

  return (
    <div className="admin-shell">
      <a className="admin-skip-link" href="#admin-main">Skip to main content</a>
      <aside className="admin-sidebar">
        <LogoMark />
        <div className="admin-sidebar-heading">WORKSPACE</div>
        <nav aria-label="Admin navigation" className="admin-nav">
            {links.map(({ label, to, end, icon }) => (
            <NavLink
              className={({ isActive }) => isActive ? 'admin-nav-link active' : 'admin-nav-link'}
              end={end}
              key={to}
              title={label}
              to={to}
            >
              <AdminNavIcon path={icon} />
              <span className="admin-nav-label">{label}</span>
            </NavLink>
          ))}
        </nav>
        <div className="admin-sidebar-bottom"><ThemeToggle /></div>
      </aside>
      <div className="admin-main-column">
        <header className="admin-topbar">
          <span className="admin-topbar-label">LAB OPERATIONS</span>
          <div className="admin-topbar-actions"><span className="admin-live"><span aria-hidden="true" /> Inventory system</span><button className="admin-button compact-admin-button" onClick={() => void signOut()} type="button">Sign out</button></div>
        </header>
        <main id="admin-main" className="admin-main" tabIndex={-1}>
          {children ?? <Outlet />}
        </main>
      </div>
      <nav aria-label="Admin quick navigation" className="admin-mobile-nav">
        {links.slice(0, 4).map(({ label, to, end, icon }) => <NavLink className={({ isActive }) => isActive ? 'mobile-admin-link active' : 'mobile-admin-link'} end={end} key={to} to={to}><AdminNavIcon path={icon} /><span>{label}</span></NavLink>)}
        <details className="mobile-admin-more">
          <summary><span aria-hidden="true">···</span><span>More</span></summary>
          <div className="mobile-admin-more-panel">
            <nav aria-label="More admin sections">
              {links.slice(4).map(({ label, to, end, icon }) => <NavLink className={({ isActive }) => isActive ? 'mobile-admin-link active' : 'mobile-admin-link'} end={end} key={to} to={to}><AdminNavIcon path={icon} /><span>{label}</span></NavLink>)}
            </nav>
          </div>
        </details>
      </nav>
    </div>
  )
}
