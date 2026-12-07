# Self-Hosting Selvedge with Docker Compose

Run a complete single-node Selvedge cloud platform (Workers, KV, D1, R2 + S3 API + CORS, Queues, Workflows, Access Zero Trust, Analytics, and the Web Dashboard) in under 5 minutes without Kubernetes.

## Included Services

| Service | Role |
| --- | --- |
| `selvedge` (`selvedge all`) | Control-plane API (`:8787`), Web Dashboard (`:8785`), R2 S3 & public buckets (`:8790`), Gateway (`:8080`), Runner agent & workerd |
| `postgres` | PostgreSQL 17 metadata store (migrations run automatically on startup) |
| `seaweedfs` | S3-compatible object store for Worker modules, R2 objects, and Durable Object / D1 snapshots |
| `caddy` | Reverse proxy routing `dash.*`, `api.*`, `s3.*`, `*.r2.*`, and `*.workers.*` (with automatic HTTPS on public domains) |

## Quick Start (Local `*.localhost`)

1. Generate `.env` with random secrets:

   ```bash
   cd deploy/docker-compose
   cp .env.example .env
   sed -i.bak \
     -e "s|CHANGE_ME_MASTER_KEY|$(openssl rand -hex 32)|" \
     -e "s|CHANGE_ME_INTERNAL_TOKEN|$(openssl rand -hex 32)|" \
     -e "s|CHANGE_ME_ADMIN_TOKEN|$(openssl rand -hex 32)|" \
     -e "s|CHANGE_ME_PG_PASSWORD|$(openssl rand -hex 16)|" \
     .env && rm -f .env.bak
   ```

2. Start the stack:

   ```bash
   docker compose up -d
   ```

3. Open the Web Dashboard at **http://dash.localhost** and sign in using the `SELVEDGE_ADMIN_TOKEN` value from `.env`.
4. Create an account and an account API token in the Dashboard, then deploy with Wrangler:

   ```bash
   export CLOUDFLARE_API_BASE_URL=http://api.localhost/client/v4
   export CLOUDFLARE_API_TOKEN=<your-account-token>
   export CLOUDFLARE_ACCOUNT_ID=<your-account-id>
   npx wrangler deploy
   ```

## Production Domain & HTTPS

1. Point DNS `A` / `AAAA` records to your host:
   - `dash.example.com`, `api.example.com`, `s3.example.com`
   - `*.s3.example.com`, `*.r2.example.com`, `*.workers.example.com` (wildcard)
2. Update `.env`:

   ```dotenv
   SELVEDGE_SCHEME=https
   CADDY_SCHEME=
   DASH_HOST=dash.example.com
   API_HOST=api.example.com
   S3_HOST=s3.example.com
   R2_DEV_ZONE=r2.example.com
   WORKERS_DEV_ZONE=workers.example.com
   ```

3. For wildcard HTTPS certificates (`*.workers.example.com`, `*.r2.example.com`), either configure a Caddy DNS-01 plugin or place a wildcard TLS-terminating reverse proxy / CDN in front of Caddy.

## Enabling Built-in GeoIP (`request.cf` & Access Country Rules)

Selvedge includes a zero-dependency MaxMind DB (`.mmdb`) reader for GeoLite2-Country / GeoLite2-City / GeoLite2-ASN and DB-IP databases:

1. Place your `.mmdb` files in `./geoip/` (e.g. `GeoLite2-City.mmdb`, `GeoLite2-ASN.mmdb`).
2. Uncomment `- ./geoip:/etc/selvedge/geoip:ro` in `docker-compose.yml`.
3. Set `SELVEDGE_GEOIP_DB=/etc/selvedge/geoip/GeoLite2-City.mmdb,/etc/selvedge/geoip/GeoLite2-ASN.mmdb` in `.env`.
4. Restart `selvedge`: `docker compose up -d selvedge`.

Gateway requests will automatically populate `request.cf.{country,continent,city,region,regionCode,postalCode,timezone,latitude,longitude,isEUCountry,asn,asOrganization}` and enforce `AccessRule::Country` policies.
