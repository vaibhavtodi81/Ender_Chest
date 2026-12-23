import { Link, NavLink, Outlet } from 'react-router-dom'
import '../theme.css'

const memberLinks = [
  { label: 'Catalog', to: '/browse' },
  { label: 'My activity', to: '/my' },
  { label: 'Requests', to: '/requests' },
  { label: 'Returns', to: '/returns' },
  { label: 'Issues', to: '/issues' },
]

export function MemberLayout() {
  return (
    <div className="member-shell">
      <a className="skip-link" href="#member-main">Skip to main content</a>
      <header className="member-topbar">
        <Link className="member-brand" to="/">
          <img alt="NewtonBotics" className="brand-logo-img" src="/newtonbotics-logo.png" />
        </Link>
        <nav aria-label="Member navigation" className="member-nav">
          {memberLinks.map(({ label, to }) => <NavLink end key={to} to={to}>{label}</NavLink>)}
        </nav>
        <Link className="member-account-link" to="/profile"><span className="account-dot" aria-hidden="true" />Account</Link>
      </header>
      <div className="member-content" id="member-main" tabIndex={-1}><Outlet /></div>
      <footer className="member-footer"><span>NewtonBotics <span aria-hidden="true">/</span> Shared lab inventory</span><Link to="/">About the lab system</Link></footer>
    </div>
  )
}
