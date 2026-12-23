# NewtonBotics Lab Inventory

Inventory and loan system for the NewtonBotics robotics lab. It is a React web app backed by a Rust (Axum) API, PostgreSQL, and Redis.

- **Member portal** (anywhere): browse the catalog, check out open-shelf parts, take consumables, submit returns, see your loans and due dates, request locked components, report issues, manage passkeys and password.
- **Admin workspace** (`/admin`): inventory, members and signup approvals, locked requests and returns, overdue follow-up, issues, transaction history, reconciliation, settings.

The full behaviour contract is in [`docs/superpowers/specs/2026-12-22-newtonbotics-inventory-design.md`](docs/superpowers/specs/2026-12-22-newtonbotics-inventory-design.md).

New accounts must use `@nst.rishihood.edu.in` or an address on a subdomain of `rishihood.edu.in`. Email/password signup sends a 15-minute verification link; Google and magic-link signups verify ownership through their provider or sign-in link. Existing accounts can still sign in and reset their password.

## Repository layout

| Path | Contents |
| --- | --- |
| `apps/api` | Rust API (`src/routes`, `src/services`, `src/auth`), SQL migrations, integration tests |
| `apps/web` | React + Vite + Tailwind app and Vitest tests |
| `e2e` | Playwright end-to-end suite |
| `docs/operations` | Deployment, backup/restore, and member guide |
| `docs/superpowers` | Design spec and implementation plan |

## Local setup

1. Install Docker Compose. Rust, Node.js and npm are only needed for source development and tests.
2. Start the frontend, API, PostgreSQL 16 and Redis 7 together: `docker compose up -d --build`.

Open `http://localhost:3000`. Use that exact origin for sign-in and passkeys. The single container serves the built frontend and API and exposes PostgreSQL and Redis on ports 5432 and 6379 for local tooling. To rebuild after source changes, run `docker compose up -d --build` again.

### Create the first admin

No default account exists. Create or promote an administrator with the bootstrap CLI:

```sh
docker compose exec app create_admin
```

It prompts for an email and a name and sets **no password**. If the email already belongs to an account that never verified it, that account's password is discarded on promotion. Sign in with a configured method: Google, a magic link, or a password set through **Forgot password**. With `APP_ENV=development` and no `SMTP_PASS`, emails are printed to the API's stdout instead of being sent, so copy the link from the API terminal.

## Configuration

All settings are environment variables (see `.env.example`).

| Variable | Purpose | Default |
| --- | --- | --- |
| `DATABASE_URL` | PostgreSQL connection string | local compose database |
| `REDIS_URL` | Redis connection string | `redis://127.0.0.1:6379` |
| `APP_ENV` | `development`, `test`, or `production` | `development` |
| `APP_BASE_URL` | Public HTTPS origin; sets WebAuthn origin and the Google redirect URI | `http://localhost:5173` |
| `PORT` | API listen port | `3000` |
| `STATIC_DIR` | Built web app served by the API (unknown non-API paths return `index.html`) | `apps/web/dist` |
| `TRUST_PROXY_HEADERS` | `true` only when every request arrives through your own reverse proxy: the right-most `X-Forwarded-For` entry then becomes the client IP used for rate limits | `false` |
| `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` | Google OAuth sign-in | empty (Google sign-in unavailable) |
| `SMTP_HOST`, `SMTP_PORT`, `SMTP_USER`, `SMTP_PASS`, `SMTP_FROM` | SMTP relay settings (or default sender address when using `BREVO_API_KEY`) | Gmail host, port `465` |
| `WELCOME_EMAIL_FROM` | Optional sender address for welcome/approval/invite emails (defaults to `SMTP_FROM`) | empty |
| `BREVO_API_KEY` | Brevo HTTP API key (`xkeysib-...`); takes precedence over SMTP when set | empty |

Never commit real secrets. See [`docs/operations/deployment.md`](docs/operations/deployment.md) for the production list.

## Checks

| Command | What it runs |
| --- | --- |
| `npm run typecheck` | `cargo check` and the web TypeScript check |
| `npm test` | Rust unit and integration tests, then Vitest. Needs PostgreSQL and Redis running; each Rust test uses its own isolated schema and Redis prefix. |
| `npm run build` | Debug API build and the production web bundle |
| `npm run test:e2e` | Playwright suite (see below) |

### End-to-end tests

The Playwright config builds the web app, and starts a fresh API on `http://localhost:3110` (it never reuses a server already running there, so stop anything on that port first). It seeds and cleans up its own records, but it uses the **same PostgreSQL database and Redis as local development** by default. Point it at a throwaway database with `E2E_DATABASE_URL` and `E2E_REDIS_URL` if you want to keep dev data untouched. Install browsers once with `npx playwright install chromium`.

## Production build

```sh
npm ci
npm run build --workspace apps/web
cargo build --release -p newtonbotics-api --bin newtonbotics-api
```

Run the binary with the repository root as its working directory: the API serves `apps/web/dist` when it exists. Production requires HTTPS and `APP_ENV=production` (an `https://` `APP_BASE_URL` with any other `APP_ENV` is refused at startup). Sessions are opaque random tokens stored in Redis, so there is no signing secret to configure. Back up PostgreSQL as described in [`docs/operations/backup-restore.md`](docs/operations/backup-restore.md); Redis holds only expiring sessions and caches.

### Docker

`Dockerfile` builds one image containing the frontend, API, PostgreSQL, Redis and Caddy. Both local and production Compose start one container:

```sh
cp .env.production.example .env   # fill in DOMAIN, POSTGRES_PASSWORD, SMTP and Google values
docker compose -f compose.prod.yaml up -d --build
docker compose -f compose.prod.yaml exec app create_admin
```

See [`docs/operations/docker.md`](docs/operations/docker.md) for local HTTPS testing, backups, and updates.

## Data integrity notes

- `stock_movements` and `audit_logs` are append-only journals enforced by database triggers. A deliberate repair must opt in for one transaction: `BEGIN; SET LOCAL nb.journal_maintenance = 'on'; …; COMMIT;`.
- A pending sign-up's password is bound to the verification link that was emailed, not to the account row. Verifying such a link asks for that password again, so re-registering someone else's unverified address cannot change it.
- If a notification email fails after a change was committed (approve, reject, invite, resend), the API still succeeds and returns `emailSent: false`; check the API logs and resend.

## Operations documents

- [Docker deployment](docs/operations/docker.md)
- [Deployment and pilot record](docs/operations/deployment.md)
- [Backup and restore runbook](docs/operations/backup-restore.md)
- [Member guide](docs/operations/member-guide.md)
