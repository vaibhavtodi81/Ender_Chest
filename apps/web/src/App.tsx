import { Link, Navigate, Route, Routes } from 'react-router-dom'
import { lazy, Suspense } from 'react'
import { BasketProvider } from './context/BasketContext'
import { RequireAccount } from './components/RequireAccount'

const Login = lazy(() => import('./pages/auth/Login'))
const Register = lazy(() => import('./pages/auth/Register'))
const VerifyEmail = lazy(() => import('./pages/auth/VerifyEmail'))
const MagicLink = lazy(() => import('./pages/auth/MagicLink'))
const ResetPassword = lazy(() => import('./pages/auth/ResetPassword'))
const Profile = lazy(() => import('./pages/member/Profile'))
const Onboarding = lazy(() => import('./pages/auth/Onboarding'))
const PendingApproval = lazy(() => import('./pages/auth/PendingApproval'))
const InviteAccept = lazy(() => import('./pages/auth/InviteAccept'))
const Overview = lazy(() => import('./pages/admin/Overview'))
const Inventory = lazy(() => import('./pages/admin/Inventory'))
const Settings = lazy(() => import('./pages/admin/Settings'))
const Members = lazy(() => import('./pages/admin/Members'))
const Browse = lazy(() => import('./pages/member/Browse'))
const MemberPortal = lazy(() => import('./pages/member/MemberPortal'))
const Review = lazy(() => import('./pages/member/Review'))
const Returns = lazy(() => import('./pages/member/Returns'))
const AdminReturns = lazy(() => import('./pages/admin/AdminReturns'))
const Requests = lazy(() => import('./pages/member/Requests'))
const AdminRequests = lazy(() => import('./pages/admin/AdminRequests'))
const ReportIssue = lazy(() => import('./pages/member/ReportIssue'))
const AdminReports = lazy(() => import('./pages/admin/AdminReports'))
const Transactions = lazy(() => import('./pages/admin/Transactions'))
const Reconciliation = lazy(() => import('./pages/admin/Reconciliation'))
const Overdue = lazy(() => import('./pages/admin/Overdue'))
const LazyAdminLayout = lazy(() => import('./layouts/AdminLayout').then((module) => ({ default: module.AdminLayout })))
const LazyMemberLayout = lazy(() => import('./layouts/MemberLayout').then((module) => ({ default: module.MemberLayout })))

function Home() {
  return (
    <main className="home-shell" id="main-content">
      <a className="skip-link" href="#home-content">Skip to main content</a>
      <div className="home-frame">
        <header className="home-header">
          <Link className="home-brand" to="/">
            <img alt="NewtonBotics" className="brand-logo-img" src="/newtonbotics-logo.png" />
          </Link>
          <nav aria-label="Main navigation" className="home-nav">
            <a href="#how-it-works">How it works</a>
            <Link to="/login">Workspace</Link>
          </nav>
          <Link className="home-header-cta" to="/login">Sign in <span aria-hidden="true">↗</span></Link>
        </header>

        <section aria-labelledby="home-title" className="home-hero" id="home-content" tabIndex={-1}>
          <div className="home-hero-copy">
            <div className="eyebrow"><span className="eyebrow-rule" /> A shared lab, in order</div>
            <h1 id="home-title">Make room for the <em>next build.</em></h1>
            <p>One clear place to find the parts, tools, and equipment that keep your project moving.</p>
            <div className="home-actions">
              <Link className="primary-button home-primary" to="/login">Sign in to workspace <span aria-hidden="true">↗</span></Link>
              <Link className="home-secondary" to="/register">Request membership <span aria-hidden="true">→</span></Link>
            </div>
            <p className="home-footnote"><span aria-hidden="true">↳</span> Sign in with your account to check out parts, request locked items, and record returns.</p>
          </div>
          <figure className="home-artwork" aria-labelledby="artwork-caption">
            <div className="artwork-topline"><span>NEWTONBOTICS / 01</span><span>WORKSHOP SYSTEM</span></div>
            <svg aria-hidden="true" className="bench-illustration" viewBox="0 0 520 400" fill="none" xmlns="http://www.w3.org/2000/svg">
              <path className="diagram-line" d="M44 310H120V264H164M397 114H453V176H474M64 119H130V154H159M391 286H438V250H470" />
              <path className="diagram-line faint" d="M65 335H112M421 83H462M88 88V106M449 302V322" />
              <circle className="diagram-node" cx="120" cy="310" r="5" /><circle className="diagram-node" cx="453" cy="114" r="5" />
              <circle className="diagram-node" cx="130" cy="154" r="5" /><circle className="diagram-node" cx="438" cy="250" r="5" />
              <rect x="155" y="94" width="231" height="226" rx="20" className="machine-shell" />
              <path className="machine-seam" d="M155 143H386M155 277H386" />
              <circle className="machine-bolt" cx="177" cy="116" r="4" /><circle className="machine-bolt" cx="364" cy="116" r="4" />
              <circle className="machine-bolt" cx="177" cy="298" r="4" /><circle className="machine-bolt" cx="364" cy="298" r="4" />
              <rect x="190" y="159" width="161" height="101" rx="11" className="machine-window" />
              <path className="machine-trace" d="M209 222H228L240 199L253 230L267 182L282 218H332" />
              <circle className="trace-point" cx="332" cy="218" r="5" />
              <path className="machine-foot" d="M201 320V338H340V320M218 338V352M323 338V352M192 352H366" />
              <rect x="214" y="174" width="57" height="8" rx="4" className="machine-detail" />
              <rect x="214" y="242" width="31" height="5" rx="2.5" className="machine-detail muted" />
              <rect x="253" y="242" width="18" height="5" rx="2.5" className="machine-accent" />
              <path className="machine-side-detail" d="M365 169V231M375 169V231" />
              <text x="42" y="356" className="diagram-label">DISCOVER</text>
              <text x="397" y="343" className="diagram-label">ACCOUNT</text>
              <text x="43" y="371" className="diagram-caption">01 / SHARED INVENTORY</text>
              <text x="397" y="358" className="diagram-caption">02 / CLEAR CUSTODY</text>
            </svg>
            <figcaption id="artwork-caption"><span className="artwork-index">FIG 01</span><span>Tools in reach. Every return accounted for.</span></figcaption>
          </figure>
        </section>

        <section aria-labelledby="workflow-title" className="home-workflow" id="how-it-works">
          <div className="workflow-intro"><span className="eyebrow">THE WORKFLOW</span><h2 id="workflow-title">From shelf to workbench.</h2></div>
          <ol className="workflow-steps">
            <li><span className="workflow-number">01</span><div><h3>Find what you need</h3><p>Search by name, category, storage, or item type.</p></div><span className="workflow-arrow" aria-hidden="true">↗</span></li>
            <li><span className="workflow-number">02</span><div><h3>Request or check out</h3><p>Prepare a basket online. Locked items are handed over by a lab manager.</p></div><span className="workflow-arrow" aria-hidden="true">↗</span></li>
            <li><span className="workflow-number">03</span><div><h3>Return with confidence</h3><p>Record condition when returning items so shared stock stays accurate.</p></div><span className="workflow-arrow" aria-hidden="true">↗</span></li>
          </ol>
        </section>

        <footer className="home-footer"><span>NewtonBotics <span aria-hidden="true">/</span> Lab inventory</span><nav aria-label="Footer navigation"><Link to="/login">Sign in</Link><Link to="/register">Request membership</Link></nav></footer>
      </div>
    </main>
  )
}

function NotFound() {
  return <main className="auth-page">
    <section className="auth-card" aria-labelledby="not-found-title">
      <div className="eyebrow">PAGE NOT FOUND</div>
      <h1 id="not-found-title">That page isn’t here.</h1>
      <p className="auth-intro">The address may be outdated, or the page may have moved.</p>
      <nav aria-label="Page not found links" className="auth-form">
        <Link className="primary-button" to="/">Go to home</Link>
        <Link className="quiet-button" to="/login">Sign in</Link>
      </nav>
    </section>
  </main>
}

function RouteLoading() {
  return <main className="route-loading" aria-live="polite" role="status"><span aria-hidden="true" />Loading page…</main>
}

export default function App() {
  return <BasketProvider><Suspense fallback={<RouteLoading />}><Routes>
    <Route path="/" element={<Home />} />
    <Route path="/login" element={<Login />} />
    <Route path="/register" element={<Register />} />
    <Route path="/verify-email" element={<VerifyEmail />} />
    <Route path="/auth/magic" element={<MagicLink />} />
    <Route path="/auth/reset-password" element={<ResetPassword />} />
    <Route path="/auth/invite" element={<InviteAccept />} />
    <Route path="/profile" element={<RequireAccount access="any"><Profile /></RequireAccount>} />
    <Route element={<RequireAccount access="member"><LazyMemberLayout /></RequireAccount>}>
      <Route path="/my" element={<MemberPortal />} />
      <Route path="/browse" element={<Browse />} />
      <Route path="/review" element={<Review />} />
      <Route path="/returns" element={<Returns />} />
      <Route path="/requests" element={<Requests />} />
      <Route path="/issues" element={<ReportIssue />} />
    </Route>
    <Route path="/kiosk" element={<Navigate replace to="/login" />} />
    <Route path="/kiosk/home" element={<Navigate replace to="/login" />} />
    <Route path="/onboarding" element={<RequireAccount access="onboarding"><Onboarding /></RequireAccount>} />
    <Route path="/pending" element={<RequireAccount access="pending"><PendingApproval /></RequireAccount>} />
    <Route path="/admin" element={<RequireAccount access="admin"><LazyAdminLayout /></RequireAccount>}>
      <Route index element={<Overview />} />
      <Route path="inventory" element={<Inventory />} />
      <Route path="members" element={<Members />} />
      <Route path="requests" element={<AdminRequests />} />
      <Route path="returns" element={<AdminReturns />} />
      <Route path="overdue" element={<Overdue />} />
      <Route path="reports" element={<AdminReports />} />
      <Route path="transactions" element={<Transactions />} />
      <Route path="reconciliation" element={<Reconciliation />} />
      <Route path="settings" element={<Settings />} />
    </Route>
    <Route path="*" element={<NotFound />} />
  </Routes></Suspense></BasketProvider>
}
