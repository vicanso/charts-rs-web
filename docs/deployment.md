# Deployment, Storage & Configuration

[中文](./deployment-zh.md) · [Back to README](../README.md)

## Short-Link Storage Backends

Short-link storage is pluggable via pure-Rust drivers compiled in by default (`default = ["redis-store", "postgres-store", "mysql-store"]`, customizable with `--no-default-features`).

| Backend | Behavior & Expiration | Selection |
|---|---|---|
| **Memory** | Bounded in-memory earliest-expiry store with TTL (`SHORTLINK_MAXENTRIES`, `SHORTLINK_DEFAULTTTL`, `SHORTLINK_FREEMAXTTL`, `SHORTLINK_PRODEFAULTTTL`, `SHORTLINK_PROMAXTTL`). | Default when neither `REDIS_URL` nor `DATABASE_URL` is set, or `SHORTLINK_STORE=memory`. |
| **Redis** | Standalone (`redis://`), `rustls` TLS (`rediss://`), and Redis Cluster (`REDIS_CLUSTER=true`, comma-separated nodes, or `redis+cluster://` / `rediss+cluster://`). Atomic `SET ... NX EX` with tier-bounded TTL. | `REDIS_URL` set (when `DATABASE_URL` is unset), or `SHORTLINK_STORE=redis`. |
| **PostgreSQL / MySQL (SQLx)** | Structured table (`BIGSERIAL` / `BIGINT UNSIGNED AUTO_INCREMENT` surrogate PK + `UNIQUE(short_id)`) storing tier TTL (`expires_at`), `watermarked`, `owner_key_id`, `expose_meta`, and `require_read_sig`, purged every 10 minutes via background cleanup. | `DATABASE_URL` set (`postgres://`, `postgresql://`, `mysql://`, `mariadb://`), or `SHORTLINK_STORE=database` / `postgres` / `mysql`. |

If both `REDIS_URL` and `DATABASE_URL` are set without `SHORTLINK_STORE`, startup fails fast with a disambiguation error. On startup, the active external store runs a strict connectivity check (Redis `PING`; SQL `CREATE TABLE IF NOT EXISTS` when `DATABASE_AUTOMIGRATE=true`, or `SELECT 1` when `false`). `/ping` remains a lightweight process liveness probe.

```bash
# Redis standalone / TLS
REDIS_URL=redis://127.0.0.1:6379/0 charts-rs-web

# Redis Cluster
REDIS_URL=redis://node1:6379,redis://node2:6379 REDIS_CLUSTER=true charts-rs-web

# PostgreSQL (permanent short links)
DATABASE_URL=postgres://user:pass@127.0.0.1:5432/charts charts-rs-web

# MySQL (permanent short links)
DATABASE_URL=mysql://user:pass@127.0.0.1:3306/charts charts-rs-web
```

If your production database user lacks DDL permissions, set `DATABASE_AUTOMIGRATE=false` and create the table manually:

<details>
<summary>PostgreSQL &amp; MySQL manual DDL</summary>

PostgreSQL:
```sql
CREATE TABLE IF NOT EXISTS chart_short_links (
    id BIGSERIAL PRIMARY KEY,
    short_id VARCHAR(64) NOT NULL UNIQUE,
    format VARCHAR(16) NOT NULL,
    scale REAL NOT NULL,
    options JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NULL,
    watermarked BOOLEAN NOT NULL DEFAULT FALSE,
    watermark_text VARCHAR(128) NULL,
    owner_key_id VARCHAR(128) NULL,
    expose_meta BOOLEAN NOT NULL DEFAULT TRUE,
    require_read_sig BOOLEAN NOT NULL DEFAULT FALSE,
    revision BIGINT NOT NULL DEFAULT 1,
    is_fixed BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE IF NOT EXISTS chart_pro_keys (
    key_id VARCHAR(64) PRIMARY KEY,
    expires_at BIGINT NOT NULL,
    label VARCHAR(255) NOT NULL DEFAULT '',
    revoked BOOLEAN NOT NULL DEFAULT FALSE,
    created_at BIGINT NOT NULL
);
```

MySQL:
```sql
CREATE TABLE IF NOT EXISTS `chart_short_links` (
    `id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
    `short_id` VARCHAR(64) NOT NULL,
    `format` VARCHAR(16) NOT NULL,
    `scale` FLOAT NOT NULL,
    `options` JSON NOT NULL,
    `created_at` DATETIME NOT NULL,
    `expires_at` DATETIME NULL,
    `watermarked` BOOLEAN NOT NULL DEFAULT FALSE,
    `watermark_text` VARCHAR(128) NULL,
    `owner_key_id` VARCHAR(128) NULL,
    `expose_meta` BOOLEAN NOT NULL DEFAULT TRUE,
    `require_read_sig` BOOLEAN NOT NULL DEFAULT FALSE,
    `revision` BIGINT UNSIGNED NOT NULL DEFAULT 1,
    `is_fixed` BOOLEAN NOT NULL DEFAULT FALSE,
    UNIQUE KEY `uk_short_id` (`short_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS `chart_pro_keys` (
    `key_id` VARCHAR(64) NOT NULL PRIMARY KEY,
    `expires_at` BIGINT NOT NULL,
    `label` VARCHAR(255) NOT NULL DEFAULT '',
    `revoked` BOOLEAN NOT NULL DEFAULT FALSE,
    `created_at` BIGINT NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
```

</details>

## Fonts, GeoJSON Maps & Custom Themes

- **Fonts (`CHARTS_FONT_PATH` & `CHARTS_DEFAULTCJKFONT`)**: Comma-separated directories scanned recursively for `.ttf` and `.otf` files at startup (Docker defaults to `/usr/share/fonts`, bundling `Noto Sans SC` Regular/Light/Bold). Loaded fonts also register into the PDF `fontdb` for report generation; `CHARTS_DEFAULTCJKFONT` overrides the automatic CJK fallback family.
- **GeoJSON Maps (`CHARTS_MAP_PATH`)**: Comma-separated directories scanned for `.json` and `.geojson` files, registered by filename stem for `map` and `lines` charts alongside the built-in `"demo"` map.
- **Custom Presets (`CHARTS_PRESET_PATH`)**: Comma-separated directories scanned for `.json` and `.md` report presets exposed via `GET /api/presets` and `POST /api/templates/render`.
- **Custom Themes (`CHARTS_THEME_<name>`)**: Register a JSON `charts_rs::Theme` under `<name>` at startup.
- **Pro Key CLI (`charts-rs-web key ...`) & Watermark Flags**: Use `charts-rs-web key issue --days <N> [--label <name>] [--key-id <id>]`, `key extend --key-id <id> --days <N>`, or `key inspect --key <pro_key>` (requires `PROKEY_MASTERSECRET`), and start the server with `--no-watermark` or `--watermark-text <text>` to override `configs/default.yml`.

## Environment Variables

| Variable | Description | Default |
|---|---|---|
| `RUST_ENV` | Config profile (`dev` / `production`) | `dev` (Docker: `production`) |
| `BASIC_LISTEN` | HTTP bind address | `0.0.0.0:5000` (`dev`: `127.0.0.1:5000`) |
| `BASIC_REQUESTLIMIT` | Request limit setting | `1000` |
| `CHARTS_FONT_PATH` | Comma-separated font directories (`.ttf` / `.otf`) | Empty (Docker: `/usr/share/fonts`) |
| `CHARTS_MAP_PATH` | Comma-separated GeoJSON directories (`.json` / `.geojson`) | Empty (built-in `demo` only) |
| `CHARTS_THEME_<name>` | Register custom JSON theme under `<name>` | None |
| `CHARTS_PRESET_PATH` | Comma-separated custom report preset directories (`.json` / `.md`) | Empty |
| `CHARTS_DEFAULTCJKFONT` | Preferred default CJK font family when `font_family` is omitted | Empty (`Noto Sans SC` fallback) |
| `CHARTS_DEFAULTREPAIR` | Enable deterministic ingress repair by default | `true` |
| `CHARTS_THREADS` | Tokio worker threads | CPU core count |
| `MCP_ALLOWEDHOSTS` | Allowed `Host` values for `/mcp` (comma-separated; `403` otherwise) | Empty (disabled) |
| `LIMITS_MAXJSONBYTES` | Maximum request JSON payload size in bytes | `1048576` (1 MiB) |
| `LIMITS_MAXCANVASSIDE` | Maximum scaled canvas `width` / `height` in pixels | `8192` |
| `LIMITS_MAXDATAPOINTS` | Maximum total array elements across chart JSON | `100000` |
| `LIMITS_MAXMERMAIDSOURCE` | Maximum Mermaid `source` size in bytes | `65536` (64 KiB) |
| `LIMITS_MAXDOTSOURCE` | Maximum Graphviz DOT `source` size in bytes | `65536` (64 KiB) |
| `LIMITS_MAXDIAGRAMSOURCE` | Unified default source size limit in bytes for all 8 diagram DSLs (`maxDbmlSource`/`maxD2Source`/etc. can override individually) | `65536` (64 KiB) |
| `SHORTLINK_STORE` | `memory`, `redis`, `database`, `postgres`, or `mysql` | Empty (auto-detect) |
| `SHORTLINK_DEFAULTTTL` | Default short-link TTL in seconds (`memory` / `redis`) | `86400` (24h) |
| `SHORTLINK_MAXTTL` | Maximum short-link TTL in seconds (`memory` / `redis`) | `604800` (7d) |
| `SHORTLINK_FREEMAXTTL` | Maximum short-link TTL in seconds for Free tier | `86400` (24h) |
| `SHORTLINK_PRODEFAULTTTL` | Default short-link TTL in seconds for Pro tier | `2592000` (30d) |
| `SHORTLINK_PROMAXTTL` | Maximum short-link TTL in seconds for Pro tier | `7776000` (90d) |
| `SHORTLINK_MAXENTRIES` | Maximum entries for `memory` store | `10000` |
| `SHORTLINK_BASEURL` | Public URL prefix for returned short links & `/openapi.json` (inferred from `Host` if empty) | Empty |
| `REDIS_URL` | Redis URL (`redis://`, `rediss://`, `+cluster://`, or comma-separated nodes) | Empty |
| `REDIS_CLUSTER` | Force Redis Cluster mode | `false` |
| `REDIS_KEYPREFIX` | Key prefix in Redis | `charts:short_link:` |
| `DATABASE_URL` | SQLx connection URL (`postgres://`, `postgresql://`, `mysql://`, `mariadb://`) | Empty |
| `DATABASE_MAXCONNECTIONS` | SQLx pool max connections | `10` |
| `DATABASE_MINCONNECTIONS` | SQLx pool min idle connections | `0` |
| `DATABASE_ACQUIRETIMEOUT` | SQLx connection acquire timeout in seconds | `5` |
| `DATABASE_TABLENAME` | Table name (`[A-Za-z_][A-Za-z0-9_]*`, max 64 chars) | `chart_short_links` |
| `DATABASE_AUTOMIGRATE` | Auto-run `CREATE TABLE IF NOT EXISTS` & column migrations at startup | `true` |
| `PROKEY_MASTERSECRET` | HMAC secret used to sign/verify `ck_pro_...` Pro Keys and Signed URLs | Empty (disabled) |
| `PROKEY_STATICKEYS` | Comma-separated raw static Pro Key strings (e.g. `static-key-1,static-key-2`) | Empty |
| `PROKEY_ADMINTOKEN` | Bearer token enabling `POST /api/admin/pro-keys` | Empty (disabled) |
| `PROKEY_WEBHOOKSECRET` | HMAC-SHA256 secret enabling `POST /api/webhooks/sponsor` | Empty (disabled) |
| `PROKEY_FREERPM` | Per-IP Free-tier request limit per minute | `60` |
| `PROKEY_PRORPM` | Per-key Pro-tier request limit per minute | `600` |
| `PROKEY_PROMAXJSONBYTES` | Maximum request payload bytes for Pro-tier calls | `4194304` (4 MiB) |
| `WATERMARK_ENABLED` | Attach Free-tier subtle corner vector `<path>` badge | `true` |
| `WATERMARK_TEXT` | Vector badge text rendered on Free-tier outputs | `vicanso` |
| `LOG_LEVEL` | Tracing log level | `INFO` |

## Local Development

```bash
# Build embedded Web Playground (requires Node.js + Yarn)
make build-web

# Run tests, clippy, and formatting checks
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check

# Start local server with bundled CJK fonts
CHARTS_FONT_PATH=./fonts cargo run
```
