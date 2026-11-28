# charts-rs-web

[English](./README.md) · [在线试用](https://charts.vicanso.dev/) · [charts-rs](https://github.com/vicanso/charts-rs)

基于 [`charts-rs`](https://github.com/vicanso/charts-rs) 的**纯 Rust 图表与 Mermaid 渲染服务、Web 工作台及 MCP Server**。无需无头浏览器或 Node.js 运行时，即可将 **30 类图表**（28 种核心图表 + `multi` 多图拼合 + `mermaid`）与 **13 种 Mermaid 规范图** 渲染输出为 **SVG、PNG、JPEG、WebP 或 AVIF**。

[![Apache licensed](https://img.shields.io/badge/license-apache2-blue.svg)](./LICENSE)
[![Docker Image](https://img.shields.io/docker/pulls/vicanso/charts-rs-web.svg)](https://hub.docker.com/r/vicanso/charts-rs-web)
[![Build & Publish](https://github.com/vicanso/charts-rs-web/actions/workflows/publish.yml/badge.svg?branch=main)](https://github.com/vicanso/charts-rs-web/actions/workflows/publish.yml)

<p align="center">
  <img src="./images/charts-demo.png" alt="charts-rs-web 图库示例（涵盖各类统计图表与 Mermaid 图表）">
</p>

<p align="center">
  <img src="./images/workbench-mermaid.png" alt="charts-rs-web 工作台编辑与预览 Mermaid 图表">
</p>

## 核心特性

- **零浏览器依赖**：纯 Rust 完成 SVG 生成与位图栅格化编码（`SVG`、`PNG`、`JPEG`、`WebP`、`AVIF`），支持高分屏缩放倍率 `scale`（`1`–`4`）与编码质量控制。
- **30 类图表 + 13 种 Mermaid 图**：覆盖柱状图、折线图、饼图、散点/气泡图、蜡烛图、热力图、雷达图、子弹图、桑基图、和弦图、矩形树图、旭日图、甘特图、GeoJSON 地图、带迷你图的表格、`MultiChart` 组合画布以及 13 种 Mermaid 图表引擎。
- **Web 工作台与图库**：内置 React + Monaco 编辑器，提供 74 个内置示例（60 个图表变体 + 14 个 Mermaid 示例），支持 `Mermaid` / `JSON` 双编辑模式、简化/完整参数切换、SVG 压缩开关、明暗主题同步以及一键短链分享（`/s/{id}` 与 `/?s={id}` 自动回填编辑器）。
- **无状态 MCP Server（`/mcp`）与 LLM 文档（`/llms.txt`、`/llms-full.txt`）**：基于 Streamable HTTP 的 MCP 接口，提供 6 个工具与 8 个 `charts://` 资源/模板，支持 `essential`/`full` 两档 Draft 2020-12 JSON Schema、单次最多返回 50 条结构化 `ValidationIssue` 校验错误及 CJK 字体提示。
- **可插拔短链存储**：默认使用有界内存 TTL 存储；支持切换至 **Redis**（单机、`rediss://` TLS、Cluster 集群，按 TTL 自动过期），或通过纯 Rust **SQLx** 连接 **PostgreSQL / MySQL** 实现永久追加存储。

## 快速开始

使用 Docker 一键运行（镜像已预置 `Noto Sans SC` 中文字体与前端静态资源）：

```bash
docker run -d --restart=always \
  -p 5000:5000 \
  --name charts-rs-web \
  vicanso/charts-rs-web
```

启动后可在浏览器打开 `http://127.0.0.1:5000` 使用 Web 工作台与图库，或直接调用 HTTP 接口：

```bash
# 生成 2x 高清 PNG 柱状图
curl -sX POST 'http://127.0.0.1:5000/api/charts/png?scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"bar","theme":"grafana","x_axis_data":["Mon","Tue","Wed"],"series_list":[{"name":"Visits","data":[120,185,154]}]}' \
  -o chart.png

# 渲染 Mermaid 流程图为 SVG
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"mermaid","source":"flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"}' \
  -o flow.svg

# 创建可分享的短链
curl -sX POST 'http://127.0.0.1:5000/api/charts/short-links?format=png&scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"pie","rose_type":false,"series_list":[{"name":"Direct","data":[42]},{"name":"Search","data":[58]}]}'
```

## HTTP 接口

### 渲染与服务接口

| 接口 | 说明 |
|---|---|
| `POST /api/charts/svg` | 根据 JSON 参数生成 SVG（`image/svg+xml`）。 |
| `POST /api/charts/png` | 生成 PNG（`image/png`）。支持 `?scale=<1..4>`（或 JSON `"scale"`，Query 优先，默认 `1`）与 JSON `"quality"`（`0`–`100`）。 |
| `POST /api/charts/jpeg` | 生成 JPEG（`image/jpeg`）。支持 `scale` 与 `quality`（`0` 默认 `92`）。 |
| `POST /api/charts/webp` | 生成无损 WebP（`image/webp`）。支持 `scale`。 |
| `POST /api/charts/avif` | 生成 AVIF（`image/avif`，编码耗时较长）。支持 `scale` 与 `quality`（`0` 默认 `90`）。 |
| `GET /api/charts?opts=<json>&format=<svg\|png\|jpeg\|webp\|avif>&scale=<1..4>` | 通过 URL 查询参数直接预览图表（`format` 默认 `svg`，`scale` 默认 `1`）。 |
| `POST /api/charts/short-links?format=<...>&scale=<1..4>&ttl=<secs>` | 校验并试渲染 SVG（位图同时校验缩放后像素尺寸上限）通过后创建 10 位 NanoID 短链，返回 `{ id, path, url, format, scale, ttl, expires_at }`。 |
| `GET /s/{id}?format=<...>&scale=<1..4>` | 读取短链配置并渲染输出（支持 `?format=&scale=` 临时覆盖；不存在或已过期返回 `404`）。 |
| `GET /api/charts/short-links/{id}` | 获取短链保存的原始 JSON 配置与元信息（供工作台 `/?s={id}` 自动回填；SQL 永久存储下 `expires_at` 为 `null`）。 |
| `GET /api/basic-info` | 返回已加载字体 `families`、内置主题 `themes`、已注册地图 `maps`、支持类型 `chart_types` 及 `charts-rs` 版本号。 |
| `GET /api/examples` | 返回后端统一示例库（60 个图表变体 + 14 个 Mermaid 示例）。 |
| `GET /api/fonts/default` | 返回内嵌 `Roboto` 字体文件，用于保证浏览器 SVG 文本与服务端排版一致。 |
| `GET /llms.txt` / `GET /llms-full.txt` | 随服务端实时状态自动生成的 Markdown 服务指南与完整 JSON/Mermaid 参考文档。 |
| `GET /ping` | 轻量进程存活检查（返回 `pong`）。 |
| `POST /mcp` | 无状态 Streamable HTTP MCP 接口。 |

### 常用参数与严格校验

所有图表 JSON 参数在渲染前均会执行严格校验：未知字段（带拼写相近提示）、类型错误、未知枚举或尺寸超限都会直接返回 HTTP `400` JSON `{ "message", "category", "code", "status", "extra" }`，不会静默忽略。

- `type`：图表类型（省略或为空时默认 `"bar"`；兼容旧别名 `"multi_chart"` → `"multi"`、`"guage"` → `"gauge"`）。
- `theme`：支持 10 种内置主题：`light`、`dark`、`ant`、`vintage`、`shine`、`walden`、`westeros`、`chalk`、`grafana`、`shadcn`（以及通过 `CHARTS_THEME_<name>` 注册的自定义主题）。
- `scale`：位图缩放倍率，范围 `1.0`–`4.0`（`svg` 会忽略）。HTTP API 默认 `1.0`，MCP 与 Web 工作台默认 `2.0`，缩放后的像素边长仍受 `LIMITS_MAXCANVASSIDE` 限制。
- `quality`：范围 `0`–`100`（默认 `0`）。对 **PNG**：`0` 保持无损 32-bit RGBA PNG，`1`–`100` 使用 NeuQuant 减色（64–256 色、deflate 1–9）；对 **JPEG / AVIF**：`0` 分别使用默认质量 `92` / `90`；**WebP** 为无损编码。
- `compact`：设为 `true` 时压缩 SVG（去空白、相对路径、合并网格线，画面不变体积缩小约 20–30%；位图输出会先压缩 SVG 再栅格化）。
- `font_family`：默认 `Roboto`。未注册字体会静默回退到 `Roboto` 测量文字宽度；包含中文等 CJK 字符时，请显式指定已加载的中文字体（如 `"Noto Sans SC"`）。
- `texts`：在图表任意位置叠加文字、来源标注或水印（`reserve: true` 时预留边距空间）。
- `geo_json`：`map` 与 `lines` 支持直接传入 GeoJSON 对象或预注册地图名（内置 `"demo"`，或通过 `CHARTS_MAP_PATH` 加载）。

全部 30 类图表的完整 JSON 字段表请访问运行中服务的 `GET /llms-full.txt`，或查阅 [`charts-rs/docs/json-zh.md`](https://github.com/vicanso/charts-rs/blob/main/docs/json-zh.md)。

## 支持的图表类型与 Mermaid

### 全部 30 种图表 `type`

| `type` | 说明与主要变体 |
|---|---|
| `bar` | 柱状图（默认）、分组、堆叠（`stack`）、百分比堆叠（`stack_percent`）、柱线混合（`category: "line"`）、误差线（`error_bar`） |
| `horizontal_bar` | 水平柱状图（支持 `series_label_position`） |
| `line` | 折线图与面积图（`series_fill`）、平滑曲线、阶梯线（`step`）、置信区间带（`band`）、数值/时间连续 X 轴（`x_axis_values`）、`mark_points` |
| `pie` | 南丁格尔玫瑰图（默认 `rose_type: true`）、按比例饼图/环形图（`rose_type: false`、`inner_radius`）、半环（`end_angle`）、嵌套多环（`ring`） |
| `radar` | 多边形或同心圆（`shape: "circle"`）多轴雷达图（`indicators`） |
| `scatter` | 散点图、气泡图（`bubble`）、回归曲线（`regression`）、密度等高线（`contour`）、边缘直方图（`marginal`） |
| `candlestick` | K 线图与 OHLC 图（`candlestick_style: "ohlc"`，每组 4 个数值：开盘、收盘、最低、最高） |
| `table` | 数据表格，支持自定义列宽/样式及单元格内嵌迷你图（单元格传入 `number[]`，支持 `sparkline_type`） |
| `heatmap` | 矩阵热力图、分段阈值着色（`thresholds`）、打卡图（`symbol: "circle"`） |
| `funnel` | 漏斗图 |
| `waterfall` | 瀑布图 |
| `calendar` | 日历热力图 |
| `gauge` | 仪表盘、分段阈值（`thresholds`）、多环进度（`multi_ring`），兼容别名 `guage` |
| `treemap` | 矩形树图 |
| `box_plot` | 箱线图 |
| `sunburst` | 旭日图 |
| `sankey` | 桑基图（支持 `orient` 横向/纵向） |
| `tree` | 正交（`orient`）与径向（`layout: "radial"`）树图 |
| `graph` | 关系图（`nodes`、`links`） |
| `parallel` | 平行坐标图 |
| `theme_river` | 主题河流图 |
| `histogram` | 直方图 |
| `polar_bar` | 极坐标柱状图 |
| `chord` | 和弦图 |
| `gantt` | 甘特图 |
| `map` | 区域着色地图（`geo_json` 传入 GeoJSON 对象或预注册地图名） |
| `lines` | 平面或地图上的起点—终点流向图（`geo_json`、`lines`、`projection`） |
| `bullet` | 子弹图（指标与目标值、定性区间 `ranges` 对比） |
| `mermaid` | 纯 Rust Mermaid 渲染器（`source`、`allow_links`） |
| `multi` | 多图表组合画布（`child_charts`、`align_plots`、`gap`，兼容别名 `multi_chart`） |

### Mermaid 图表支持

`type: "mermaid"` 无需 Puppeteer 或 Chromium，纯 Rust 支持 **13 种规范图** 与 **7 个别名**：

- **规范图**：`flowchart`、`sequenceDiagram`、`stateDiagram-v2`、`classDiagram`、`erDiagram`、`mindmap`、`quadrantChart`、`pie`、`gantt`、`sankey-beta`、`xychart-beta`、`radar-beta`、`treemap-beta`
- **别名**：`graph` → `flowchart`、`stateDiagram` → `stateDiagram-v2`、`classDiagram-v2` → `classDiagram`、`sankey` → `sankey-beta`、`xychart` → `xychart-beta`、`radar` → `radar-beta`、`treemap` → `treemap-beta`
- **超链接安全策略（`allow_links`）**：HTTP 接口默认 `true`（仅放行 `http://`、`https://`、`mailto:` 与相对路径，拦截 `javascript:`/`data:`）；MCP 工具 `render_mermaid` 与 `render_chart("mermaid")` 为安全起见默认 `false`。

```json
{
  "type": "mermaid",
  "theme": "grafana",
  "source": "flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"
}
```

## MCP Server（`/mcp`）

服务在 `/mcp` 提供无状态 Streamable HTTP MCP 接口，供 AI 助手发现 Schema、校验参数并直接生成图表：

- **工具（6 个）**：`list_chart_types`、`get_chart_schema`（`essential` / `full`）、`validate_chart`、`render_chart`、`validate_mermaid`、`render_mermaid`（MCP 位图输出默认 `png`、`scale: 2`）。
- **资源与模板（8 个）**：`charts://themes`、`charts://fonts`、`charts://maps`、`charts://mermaid/capabilities`、`charts://llms.txt`、`charts://llms-full.txt`、`charts://examples/{type}`、`charts://examples/mermaid/{diagram}`。

在 Claude Code 中接入：

```bash
claude mcp add --transport http charts http://127.0.0.1:5000/mcp
```

或配置 `.mcp.json`：

```json
{
  "mcpServers": {
    "charts": {
      "type": "http",
      "url": "http://127.0.0.1:5000/mcp"
    }
  }
}
```

默认不校验请求 `Host`；如需限制，可通过 `MCP_ALLOWEDHOSTS`（逗号分隔，如 `charts.example.com`）启用白名单校验，不在白名单中的请求返回 HTTP `403`。

## 短链存储后端（Memory / Redis / PostgreSQL / MySQL）

默认构建已启用纯 Rust 驱动（Cargo features：`default = ["redis-store", "postgres-store", "mysql-store"]`，可通过 `--no-default-features` 按需裁剪）：

| 后端 | 行为与过期策略 | 启用方式 |
|---|---|---|
| **Memory** | 有界内存存储，按 TTL 过期并自动淘汰最早过期条目（`SHORTLINK_MAXENTRIES`、`SHORTLINK_DEFAULTTTL`、`SHORTLINK_MAXTTL`）。 | 未配置 `REDIS_URL` 与 `DATABASE_URL` 时默认使用，或显式设置 `SHORTLINK_STORE=memory`。 |
| **Redis** | 支持单机（`redis://`）、`rustls` TLS（`rediss://`）及 Cluster 集群（`REDIS_CLUSTER=true`、逗号分隔多节点或 `redis+cluster://` / `rediss+cluster://`），使用 `SET ... NX EX` 原子判重写入与 TTL 过期。 | 配置 `REDIS_URL`（且未配 `DATABASE_URL`）自动启用，或设置 `SHORTLINK_STORE=redis`。 |
| **PostgreSQL / MySQL（SQLx）** | 纯永久追加写结构化表（自增 `BIGSERIAL` / `BIGINT UNSIGNED AUTO_INCREMENT` 主键 + `UNIQUE(short_id)` 唯一索引），忽略 `ttl`（响应中 `ttl` 与 `expires_at` 返回 `null`）。 | 配置 `DATABASE_URL`（`postgres://`、`postgresql://`、`mysql://`、`mariadb://`）自动启用，或设置 `SHORTLINK_STORE=database` / `postgres` / `mysql`。 |

服务启动时会对选中的外部存储执行强连通性校验（Redis 执行 `PING`；SQL 按 `DATABASE_AUTOMIGRATE` 执行幂等建表或 `SELECT 1`），失败则直接退出报错；运行期 `/ping` 保持轻量进程存活检查。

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
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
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
    UNIQUE KEY `uk_short_id` (`short_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
```

</details>

## 配置与环境变量

| 变量 | 说明 | 默认值 |
|---|---|---|
| `RUST_ENV` | 配置环境（`dev` / `production`） | `dev`（Docker 为 `production`） |
| `BASIC_LISTEN` | 服务监听地址 | `0.0.0.0:5000`（`dev` 为 `127.0.0.1:5000`） |
| `BASIC_REQUESTLIMIT` | 请求连接限制配置 | `1000` |
| `CHARTS_FONT_PATH` | 字体目录列表（`,` 分隔，扫描 `.ttf` / `.otf`） | 空（Docker 默认 `/usr/share/fonts`） |
| `CHARTS_MAP_PATH` | GeoJSON 地图目录列表（`,` 分隔，扫描 `.json` / `.geojson`） | 空（仅内置 `demo`） |
| `CHARTS_THEME_<name>` | 注册自定义 JSON 主题（`<name>` 为主题名） | 无 |
| `CHARTS_THREADS` | Tokio 工作线程数 | CPU 核数 |
| `MCP_ALLOWEDHOSTS` | `/mcp` 允许的 `Host` 列表（`,` 分隔，不在列表中返回 403） | 空（不校验） |
| `LIMITS_MAXJSONBYTES` | 单次请求允许的最大 JSON 字节数 | `1048576`（1 MiB） |
| `LIMITS_MAXCANVASSIDE` | 缩放后画布 `width` / `height` 上限（像素） | `8192` |
| `LIMITS_MAXDATAPOINTS` | 全部 JSON 数组元素总数上限 | `100000` |
| `LIMITS_MAXMERMAIDSOURCE` | Mermaid `source` 最大字节数 | `65536`（64 KiB） |
| `SHORTLINK_STORE` | 短链存储后端：`memory`、`redis`、`database`、`postgres` 或 `mysql` | 空（自动识别） |
| `SHORTLINK_DEFAULTTTL` | 短链默认过期时间（秒，仅 `memory` / `redis` 生效） | `86400`（24 小时） |
| `SHORTLINK_MAXTTL` | 短链允许的最大过期时间（秒，仅 `memory` / `redis` 生效） | `604800`（7 天） |
| `SHORTLINK_MAXENTRIES` | `memory` 短链存储最大条数 | `10000` |
| `SHORTLINK_BASEURL` | 返回短链的完整 URL 前缀（为空时按 `Host` 自动推导） | 空 |
| `REDIS_URL` | Redis 连接串（`redis://`、`rediss://`、`+cluster://` 或逗号分隔节点） | 空 |
| `REDIS_CLUSTER` | 是否强制启用 Redis Cluster 模式 | `false` |
| `REDIS_KEYPREFIX` | Redis 短链 Key 前缀 | `charts:short_link:` |
| `DATABASE_URL` | SQLx 数据库连接串（`postgres://`、`postgresql://`、`mysql://`、`mariadb://`） | 空 |
| `DATABASE_MAXCONNECTIONS` | 数据库连接池最大连接数 | `10` |
| `DATABASE_MINCONNECTIONS` | 数据库连接池最小空闲连接数 | `0` |
| `DATABASE_ACQUIRETIMEOUT` | 获取数据库连接超时时间（秒） | `5` |
| `DATABASE_TABLENAME` | 存储短链的数据表名（仅允许 ASCII 字母、数字与 `_`，最长 64 字符） | `chart_short_links` |
| `DATABASE_AUTOMIGRATE` | 启动时是否自动执行幂等 `CREATE TABLE IF NOT EXISTS` | `true` |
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

## 开源协议

本项目基于 [Apache-2.0 协议](./LICENSE) 开源。
