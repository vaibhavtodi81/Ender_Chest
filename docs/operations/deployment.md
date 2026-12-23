# Production deployment and pilot record

## Readiness record

Production deployment is **blocked** until the fields below have named values and the access needed to configure them is available. Do not put credentials in this file or in Git.

| Prerequisite | Value / owner | State |
| --- | --- | --- |
| Hosting provider and Rust service runtime | TBD | Blocked |
| Public domain and DNS owner | TBD | Blocked |
| `APP_BASE_URL` (HTTPS origin) | TBD | Blocked |
| PostgreSQL provider, version, and private connection plan | TBD | Blocked |
| Redis provider, version, and private connection plan | TBD | Blocked |
| Production secret-store owner | TBD | Blocked |
| Google OAuth client owner and production client ID | TBD | Blocked |
| Gmail mailbox and App Password owner | TBD | Blocked |
| Club deployment and backup restore owner | TBD | Blocked |

## Deployment procedure

> **Docker option:** a self-hosted VM can run the whole stack (Caddy with automatic HTTPS, API, PostgreSQL, Redis) from `compose.prod.yaml`; see [`docker.md`](docker.md). The steps below describe a manual or managed-provider deployment.

1. Build the production SPA and API from the release commit:

   ```sh
   npm ci
   npm run build --workspace apps/web
   cargo build --release --manifest-path apps/api/Cargo.toml --bin newtonbotics-api
   ```

2. Deploy `target/release/newtonbotics-api` and `apps/web/dist` together. Start the API with the repository root as its working directory, or configure an equivalent static asset path: the API serves `apps/web/dist` when it exists. Put the service behind the provider's HTTPS ingress and forward requests to the API port.

3. Set these values in the provider's secret store or protected service environment:

   ```text
   APP_ENV=production
   APP_BASE_URL=https://<approved-domain>
   PORT=<provider-assigned-port>
   DATABASE_URL=<private-managed-postgresql-url>
   REDIS_URL=<private-managed-redis-url>
   TRUST_PROXY_HEADERS=<true only if a trusted reverse proxy fronts the API, otherwise false>
   GOOGLE_CLIENT_ID=<production-client-id>
   GOOGLE_CLIENT_SECRET=<production-client-secret>
   SMTP_HOST=smtp.gmail.com
   SMTP_PORT=465
   SMTP_USER=<club-mailbox>
   SMTP_PASS=<gmail-app-password>
   SMTP_FROM=<verified-sender-address>
   ```

   Keep database and Redis access private to the application and operations network. Use separate production credentials and data; never copy local test credentials into the hosted environment.

4. Set the Google OAuth authorized redirect URI to `${APP_BASE_URL}/api/auth/google/callback`. Confirm the provider's TLS certificate is valid before allowing members to sign in; WebAuthn and secure cookies depend on the production HTTPS origin.

5. Start the service and check the home page, `/api/health`, sign-in, and `/admin/settings`. Use **Send test email** there and verify delivery to an inbox controlled by the club.

6. Record the release commit, deploy time, service version, health check, test-email result, and operator below.

## Deployment record

| Field | Record |
| --- | --- |
| Release commit | TBD |
| Provider / environment | TBD |
| Deploy date and operator | TBD |
| HTTPS and health check | Not run; host is not configured |
| Gmail test email | Not run; production credentials are unavailable |
| Google OAuth sign-in | Not run; production client is unavailable |
| Rollback release and procedure | TBD with hosting provider |

## Initial setup and pilot acceptance

After the deployment and restore checks pass:

1. Run `cargo run --release --manifest-path apps/api/Cargo.toml --bin create_admin` in the production service environment. Enter the named administrator email and name at the prompt. The command sets no password; use one of the configured sign-in methods.
2. Count physical stock with the inventory owner. Confirm each component's base unit, then record stock using reasoned `RECEIVE` movements. Do not import unverified estimates as owned stock.
3. Remove test/demo records and enroll initial members or approve signups from `/admin/members`.
4. Run a one-week pilot with volunteers. Compare the physical count with `/admin/reconciliation`, review overdue items and pending locked returns, and resolve every discrepancy with a reasoned adjustment.
5. Record pilot dates, volunteer count, discrepancies, actions, and acceptance below.

| Pilot field | Record |
| --- | --- |
| Pilot owner and dates | TBD |
| Volunteer count | TBD |
| Reconciliation result and outstanding discrepancies | Not run |
| Overdue workflow result | Not run |
| Member feedback and follow-up owner | TBD |
| Pilot accepted by / date | Pending |
