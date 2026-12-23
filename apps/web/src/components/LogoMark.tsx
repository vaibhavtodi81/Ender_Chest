import { Link } from 'react-router-dom'

export function LogoMark() {
  return (
    <Link className="admin-logo" to="/admin">
      <img alt="NewtonBotics" className="brand-logo-img admin-logo-img" src="/newtonbotics-logo.png" />
    </Link>
  )
}
