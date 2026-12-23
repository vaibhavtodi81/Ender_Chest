# AGENTS.md

Guidance for AI coding agents and new contributors working in this repository. Humans should start with [README.md](README.md); this file records the rules and gotchas that are not obvious from the code.

## What this is

NewtonBotics Lab Inventory: a club lab tracks components, checkouts, returns, consumables, requests and issues.

- `apps/api` — Rust (axum 0.8, sqlx, redis, webauthn-rs, lettre). Routes in `src/routes`, business logic in `src/services`, auth in `src/auth`, migrations in `migrations/`.
- `apps/web` — React 19 + Vite + Tailwind, Vitest tests in `tests/` and `src/*.test.tsx`.
- `e2e` — Playwright suite. `docs/operations` — deployment, Docker, backup/restore, member guide.
- Design spec: `docs/superpowers/specs/2026-12-22-newtonbotics-inventory-design.md`.

## Commands

```sh
docker compose up -d --build          # frontend/API + PostgreSQL 16 + Redis 7 in one container
npm run dev --workspace apps/web      # optional Vite server on http://localhost:5173
cargo test --workspace                # API tests (need the local Postgres and Redis)
npm run test --workspace apps/web -- --run
npm run typecheck                     # cargo check + tsc
cargo fmt --check && cargo clippy --workspace --all-targets
```

Do not start work by guessing a database: `DATABASE_URL` defaults to the local dev database.

## Rules that matter

- **Tests first.** Write the failing test, then the fix. API integration tests live in `apps/api/tests/`; each test gets an isolated Postgres schema and Redis prefix from `tests/common/mod.rs` (`spawn_test_app`, `spawn_test_app_with_config`, `spawn_test_app_with_failing_mailer`).
- **Journals are append-only.** `stock_movements` and `audit_logs` reject UPDATE/DELETE/TRUNCATE through triggers. A deliberate repair must run `SET LOCAL nb.journal_maintenance = 'on'` inside its own transaction. Every movement must satisfy `owned_delta = available + borrowed + damaged + other_unavailable`. Never edit a past journal row to "fix" a balance; append a compensating movement.
- **Stock changes are transactional.** Lock order is components (ordered by id) then balances; use `FOR UPDATE`/`FOR SHARE` as the existing services do, check the member is ACTIVE with `require_active_member_locked`, and write the journal row in the same transaction. Mutating requests carry idempotency keys (`services/idempotency.rs`).
- **Migrations** are numbered, forward-only files embedded at compile time. `apps/api/build.rs` makes cargo rebuild when `migrations/` changes. Never edit a migration that has shipped; add a new one.
- **Auth.** Sessions are opaque tokens in Redis (there is no signing secret). Unauthenticated auth endpoints must call `auth::throttle::enforce` with the `ClientIp` extractor. `X-Forwarded-For` is honoured only when `TRUST_PROXY_HEADERS=true` (Docker behind Caddy). Password hashing goes through `auth::password` async helpers; login must stay constant-time for unknown emails.
- **Pending sign-ups.** The registration password is bound to the emailed verification token (`auth_tokens.password_hash`), not to the shared UNVERIFIED account row. Do not move it back.
- **Email after commit is best-effort.** Once a change is committed, a mail failure must not fail the request: log it, return `emailSent: false` (admin flows) or send in the background (public flows).
- **Config.** `config.rs` fails fast on bad values; an `https://` `APP_BASE_URL` requires `APP_ENV=production`. Never hardcode secrets; add new variables to `.env.example` and the README table.
- **Errors** use the `AppError` envelope `{"error": {"code", "message"}}`; do not leak SQL or internal paths. Unknown `/api/*` paths return a JSON 404, every other unknown path serves the SPA shell.
- **Lists are bounded.** New list queries need a `LIMIT` (and a stable `ORDER BY`).
- **Style.** Small focused files (aim under 400 lines, hard ceiling 800), immutable data, no `unwrap()` outside tests, no `console.log`. Run `cargo fmt` before finishing.

## End-to-end tests

`npm run test:e2e` builds the web app, starts its own API on port 3110 and never reuses a running server. It talks to the database named by `E2E_DATABASE_URL` and the Redis in `E2E_REDIS_URL`; both default to the local **dev** services. Point them at a scratch database and a spare Redis index so test fixtures cannot touch dev data:

```sh
E2E_DATABASE_URL=postgres://newton:newton@127.0.0.1:5432/nb_e2e_scratch \
E2E_REDIS_URL=redis://127.0.0.1:6379/7 npm run test:e2e
```

Fixtures clean up after themselves and opt into journal maintenance for that transaction only.

## Docker and deployment

`Dockerfile` + `compose.prod.yaml` run Caddy (automatic HTTPS), the API/frontend, Postgres and Redis in one container. Production only publishes Caddy's ports. See [docs/operations/docker.md](docs/operations/docker.md) and [deployment.md](docs/operations/deployment.md). Copy `.env.production.example` to `.env` (never commit it). The API image links the system `libssl`.

## Working agreements

- Other people or agents may be editing the same tree. Check `git status` before large edits and do not overwrite changes you did not make.
- Do not run commands against the dev database unless that is the task; use the isolated test harness or a scratch database.
- Do not commit secrets, `.env` files, database dumps or build output (`.gitignore` covers them).
- Use Conventional Commits: `feat:`, `fix:`, `refactor:`, `docs:`, `test:`, `chore:`, `perf:`, `ci:`.
