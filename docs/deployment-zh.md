# 部署、存储与配置

[English](./deployment.md) · [返回首页](../README-zh.md)

## 短链存储后端（Memory / Redis / PostgreSQL / MySQL）

默认构建已启用纯 Rust 驱动（Cargo features：`default = ["redis-store", "postgres-store", "mysql-store"]`，可通过 `--no-default-features` 按需裁剪）：

| 后端 | 行为与过期策略 | 启用方式 |
|---|---|---|
| **Memory** | 有界内存存储，按 TTL 过期并自动淘汰最早过期条目（`SHORTLINK_MAXENTRIES`、`SHORTLINK_FREEMAXTTL`、`SHORTLINK_PRODEFAULTTTL`、`SHORTLINK_PROMAXTTL`）。 | 未配置 `REDIS_URL` 与 `DATABASE_URL` 时默认使用，或显式设置 `SHORTLINK_STORE=memory`。 |
| **Redis** | 支持单机（`redis://`）、`rustls` TLS（`rediss://`）及 Cluster 集群（`REDIS_CLUSTER=true`、逗号分隔多节点或 `redis+cluster://` / `rediss+cluster://`），使用 `SET ... NX EX` 写入与分级 TTL 过期。 | 配置 `REDIS_URL`（且未配 `DATABASE_URL`）自动启用，或设置 `SHORTLINK_STORE=redis`。 |
| **PostgreSQL / MySQL（SQLx）** | 结构化表（自增 `BIGSERIAL` / `BIGINT UNSIGNED AUTO_INCREMENT` 主键 + `UNIQUE(short_id)` 唯一索引），记录 `expires_at`、`watermarked`、`owner_key_id`、`expose_meta` 与 `require_read_sig`，并由后台 10 分钟清理任务自动回收过期短链。 | 配置 `DATABASE_URL`（`postgres://`、`postgresql://`、`mysql://`、`mariadb://`）自动启用，或设置 `SHORTLINK_STORE=database` / `postgres` / `mysql`。 |

若同时配置了 `REDIS_URL` 与 `DATABASE_URL` 且未显式指定 `SHORTLINK_STORE`，服务会在启动时直接报错提示消歧。启动阶段会对选中的外部存储执行强连通性校验（Redis 执行 `PING`；SQL 按 `DATABASE_AUTOMIGRATE` 执行幂等建表或 `SELECT 1`），失败则退出报错；运行期 `/ping` 保持轻量存活检查。

```bash
# Redis 单机 / TLS
REDIS_URL=redis://127.0.0.1:6379/0 charts-rs-web

# Redis Cluster
REDIS_URL=redis://node1:6379,redis://node2:6379 REDIS_CLUSTER=true charts-rs-web

# PostgreSQL（永久短链）
DATABASE_URL=postgres://user:pass@127.0.0.1:5432/charts charts-rs-web

# MySQL（永久短链）
DATABASE_URL=mysql://user:pass@127.0.0.1:3306/charts charts-rs-web
```

如果生产库账号无 DDL 建表权限，可设置 `DATABASE_AUTOMIGRATE=false` 并预先手工建表：

<details>
<summary>PostgreSQL 与 MySQL 手工建表 SQL</summary>

PostgreSQL：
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

MySQL：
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

## 字体、地图与自定义主题

- **字体（`CHARTS_FONT_PATH` 与 `CHARTS_DEFAULTCJKFONT`）**：启动时递归扫描指定目录列表（`,` 分隔）中的 `.ttf` 与 `.otf` 字体（Docker 镜像默认 `/usr/share/fonts`，内置 `Noto Sans SC` Regular/Light/Bold），并同步注册进 Markdown 报表 PDF 字体库；可通过 `CHARTS_DEFAULTCJKFONT` 指定默认回退 CJK 字体族名。
- **GeoJSON 地图（`CHARTS_MAP_PATH`）**：扫描目录列表（`,` 分隔）中的 `.json` 与 `.geojson` 文件，按文件名注册供 `map` 与 `lines` 图表引用（另内置示例地图 `"demo"`）。
- **自定义报表预设（`CHARTS_PRESET_PATH`）**：扫描目录列表（`,` 分隔）中的 `.json` 与 `.md` 模板预设，供 `GET /api/presets` 与 `POST /api/templates/render` 调用。
- **自定义主题（`CHARTS_THEME_<name>`）**：启动时以 JSON 形式注册自定义主题 `<name>`。
- **Pro Key CLI 与水印启动参数**：通过 `charts-rs-web key issue --days <N> [--label <name>] [--key-id <id>]`、`key extend --key-id <id> --days <N>`、`key inspect --key <pro_key>` 管理本地/数据库密钥（需配置 `PROKEY_MASTERSECRET`），并支持 `--no-watermark` 或 `--watermark-text <text>` 覆盖默认水印配置。

## 环境变量列表

| 变量 | 说明 | 默认值 |
|---|---|---|
| `RUST_ENV` | 配置环境（`dev` / `production`） | `dev`（Docker 为 `production`） |
| `BASIC_LISTEN` | 服务监听地址 | `0.0.0.0:5000`（`dev` 为 `127.0.0.1:5000`） |
| `BASIC_REQUESTLIMIT` | 请求连接限制配置 | `1000` |
| `CHARTS_FONT_PATH` | 字体目录列表（`,` 分隔，扫描 `.ttf` / `.otf`） | 空（Docker 默认 `/usr/share/fonts`） |
| `CHARTS_MAP_PATH` | GeoJSON 地图目录列表（`,` 分隔，扫描 `.json` / `.geojson`） | 空（仅内置 `demo`） |
| `CHARTS_THEME_<name>` | 注册自定义 JSON 主题（`<name>` 为主题名） | 无 |
| `CHARTS_PRESET_PATH` | 自定义报表预设目录列表（`,` 分隔，扫描 `.json` / `.md`） | 空 |
| `CHARTS_DEFAULTCJKFONT` | 省略 `font_family` 时的默认 CJK 字体族名 | 空（优先 `Noto Sans SC`） |
| `CHARTS_DEFAULTREPAIR` | 默认开启确定性入参修复 | `true` |
| `CHARTS_THREADS` | Tokio 工作线程数 | CPU 核数 |
| `MCP_ALLOWEDHOSTS` | `/mcp` 允许的 `Host` 列表（`,` 分隔，不在列表中返回 403） | 空（不校验） |
| `LIMITS_MAXJSONBYTES` | 单次请求允许的最大 JSON 字节数 | `1048576`（1 MiB） |
| `LIMITS_MAXCANVASSIDE` | 缩放后画布 `width` / `height` 上限（像素） | `8192` |
| `LIMITS_MAXDATAPOINTS` | 全部 JSON 数组元素总数上限 | `100000` |
| `LIMITS_MAXMERMAIDSOURCE` | Mermaid `source` 最大字节数 | `65536`（64 KiB） |
| `LIMITS_MAXDOTSOURCE` | Graphviz DOT `source` 最大字节数 | `65536`（64 KiB） |
| `LIMITS_MAXDIAGRAMSOURCE` | 全部 8 种图语言统一的默认 `source` 字节上限（也可按需单独设 `LIMITS_MAXD2SOURCE` 等） | `65536`（64 KiB） |
| `SHORTLINK_STORE` | 短链存储后端：`memory`、`redis`、`database`、`postgres` 或 `mysql` | 空（自动识别） |
| `SHORTLINK_DEFAULTTTL` | 短链默认过期时间（秒） | `86400`（24 小时） |
| `SHORTLINK_MAXTTL` | 短链全局最大过期时间（秒） | `604800`（7 天） |
| `SHORTLINK_FREEMAXTTL` | 免费档短链最大 TTL（秒） | `86400`（24 小时） |
| `SHORTLINK_PRODEFAULTTTL` | Pro 档短链默认 TTL（秒） | `2592000`（30 天） |
| `SHORTLINK_PROMAXTTL` | Pro 档短链最大 TTL（秒） | `7776000`（90 天） |
| `SHORTLINK_MAXENTRIES` | `memory` 短链存储最大条数 | `10000` |
| `SHORTLINK_BASEURL` | 返回短链与 `/openapi.json` 的完整 URL 前缀（为空时按 `Host` 自动推导） | 空 |
| `REDIS_URL` | Redis 连接串（`redis://`、`rediss://`、`+cluster://` 或逗号分隔节点） | 空 |
| `REDIS_CLUSTER` | 是否强制启用 Redis Cluster 模式 | `false` |
| `REDIS_KEYPREFIX` | Redis 短链 Key 前缀 | `charts:short_link:` |
| `DATABASE_URL` | SQLx 数据库连接串（`postgres://`、`postgresql://`、`mysql://`、`mariadb://`） | 空 |
| `DATABASE_MAXCONNECTIONS` | 数据库连接池最大连接数 | `10` |
| `DATABASE_MINCONNECTIONS` | 数据库连接池最小空闲连接数 | `0` |
| `DATABASE_ACQUIRETIMEOUT` | 获取数据库连接超时时间（秒） | `5` |
| `DATABASE_TABLENAME` | 存储短链的数据表名（仅允许 ASCII 字母、数字与 `_`，最长 64 字符） | `chart_short_links` |
| `DATABASE_AUTOMIGRATE` | 启动时是否自动执行幂等建表与字段迁移 | `true` |
| `PROKEY_MASTERSECRET` | 用于签发和验签 `ck_pro_...` Pro Key 与 Signed URL 的 HMAC 密钥 | 空（不启用） |
| `PROKEY_STATICKEYS` | 逗号分隔静态 Pro Key 原始字符串（如 `static-key-1,static-key-2`） | 空 |
| `PROKEY_ADMINTOKEN` | 启用 `POST /api/admin/pro-keys` 管理接口的 Bearer Token | 空（不启用） |
| `PROKEY_WEBHOOKSECRET` | 启用 `POST /api/webhooks/sponsor` 的 HMAC-SHA256 验签密钥 | 空（不启用） |
| `PROKEY_FREERPM` | 免费档单 IP 每分钟请求上限 | `60` |
| `PROKEY_PRORPM` | Pro 档单密钥每分钟请求上限 | `600` |
| `PROKEY_PROMAXJSONBYTES` | Pro 档单次请求允许的最大负载字节数 | `4194304`（4 MiB） |
| `WATERMARK_ENABLED` | 免费档是否叠加角落 `vicanso` 矢量水印角标 | `true` |
| `WATERMARK_TEXT` | 免费档渲染输出的角标文字 | `vicanso` |
| `LOG_LEVEL` | 日志级别 | `INFO` |

## 本地开发

```bash
# 构建内嵌 Web 工作台前端资源（需要 Node.js + Yarn）
make build-web

# 运行测试、静态检查与格式化校验
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check

# 启动本地服务并加载字体目录
CHARTS_FONT_PATH=./fonts cargo run
```
