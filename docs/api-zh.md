# HTTP 与 MCP 接口

[English](./api.md) · [返回首页](../README-zh.md)

## HTTP 接口

| 接口 | 说明 |
|---|---|
| `POST /api/charts/svg` | 根据 JSON 参数生成 SVG（`image/svg+xml`）。 |
| `POST /api/charts/pdf` | 生成矢量 PDF（`application/pdf`，内嵌子集字体）。支持 `?scale=<1..4>`（或 JSON `"scale"`，Query 优先，默认 `1`）。 |
| `POST /api/charts/png` | 生成 PNG（`image/png`）。支持 `?scale=<1..4>`（或 JSON `"scale"`，Query 优先，默认 `1`）与 JSON `"quality"`（`0`–`100`）。 |
| `POST /api/charts/jpeg` | 生成 JPEG（`image/jpeg`）。支持 `scale` 与 `quality`（`0` 默认 `92`）。 |
| `POST /api/charts/webp` | 生成无损 WebP（`image/webp`）。支持 `scale`。 |
| `POST /api/charts/avif` | 生成 AVIF（`image/avif`，编码耗时较长）。支持 `scale` 与 `quality`（`0` 默认 `90`）。 |
| `GET /api/charts?opts=<json>&format=<svg\|pdf\|png\|jpeg\|webp\|avif>&scale=<1..4>&repair=<true\|false>` | 通过 URL 查询参数直接预览图表（`format` 默认 `svg`，`scale` 默认 `1`；同时支持带 `pk`、`exp`、`sig` 的 Signed URL）。 |
| `POST /api/charts/validate` | 严格只读校验图表或图语言 JSON（不自动修复），返回 `{ valid, issues, warnings }`。 |
| `POST /api/charts/signed-url?format=<...>&scale=<1..4>&ttl=<secs>&watermark_text=<text>` | 需 Pro Key；签发无状态 HMAC 签名且去水印（或带自定义 `watermark_text`）的 `/api/charts?...&pk=...&exp=...&sig=...` 直链。 |
| `POST /api/charts/short-links?format=<...>&scale=<1..4>&ttl=<secs>&signed_read=<true\|false>&expose_meta=<true\|false>&watermark_text=<text>&short_link_id=<id>` | 规范化修复、校验并试渲染通过后创建 10 位 NanoID 短链（Pro Key 可传入 `short_link_id` 创建/刷新固定短链；免费档上限 `86400`s / 24h；Pro Key 默认 `2592000`s / 30d、上限 `7776000`s / 90d），返回 `{ id, path, url, format, scale, ttl, expires_at, applied_fixes, watermarked, watermark_text?, expose_meta, signed_read, revision, is_fixed, updated? }`。 |
| `PUT /api/charts/short-links/{id}?format=<...>&scale=<1..4>&ttl=<secs>&signed_read=<true\|false>&expose_meta=<true\|false>&watermark_text=<text>` | 需 Pro Key；幂等创建或原地更新归属同一 `owner_key_id` 的固定短链（`4..=64` 位 ASCII `[A-Za-z0-9_-]`），每次更新递增 `revision` 立即刷新强 ETag，且仅对固定短链返回 `Cache-Control: public, max-age=60, must-revalidate`；被他人占用时返回 `403`。 |
| `GET /s/{id}[.{ext}]?format=<...>&scale=<1..4>` | 读取短链配置并渲染输出；支持 `.svg` / `.pdf` / `.png` / `.jpeg` / `.jpg` / `.webp` / `.avif` 后缀覆盖格式（无法识别的后缀回退为存储格式，`?format=`/`?scale=` 优先级更高；当 `signed_read=true` 时需带有效 `?exp=...&sig=...`；不存在或已过期返回 `404`）。 |
| `GET /api/charts/short-links/{id}` | 获取短链保存的原始 JSON 配置与元信息（供工作台 `/?s={id}` 自动回填；`expose_meta=false` 且未提供匹配 Pro Key 时拒绝读取）。 |
| `POST /api/reports/render` | 无状态多图 Markdown 报表渲染（支持 `application/json` 与 `text/markdown`），可输出多页 A4 矢量 PDF（含 `X-Charts-Page-Count` 响应头）、连续长图 PNG/SVG、JPEG、WebP 或短链（`output=short_link` / `short_link_id`），支持白标 `watermark_text` 与页脚 `footer_text`。 |
| `GET /api/presets` / `GET /api/presets/{name}` | 获取内置预设（`weekly_kpi`、`daily_inspection`、`sql_insight`、`billing_statement`、`weekly_report`）及 `CHARTS_PRESET_PATH` 自定义预设目录的元信息、变量模式与 `sample_data`。 |
| `POST /api/templates/render` | 将 `data` 以类型安全占位符（`{{path}}`、`{{$json:path}}`、`{{#each}}`）绑定到预设 `preset` 或内联 `template`（Chart JSON 或 Markdown），返回二进制输出或短链（`output=short_link` / `short_link_id`），支持 `watermark_text` 与（Markdown 模板）`footer_text`。 |
| `GET /openapi.json` | 面向 Dify、Coze、FastGPT 与 GPT Actions 的 OpenAPI 3.1.0 规范文档（含 `BearerAuth` 与动态推导 `servers[0].url`）。 |
| `POST /api/admin/pro-keys` | 管理端 Pro Key 签发、续期、吊销与查询接口（`Authorization: Bearer <PROKEY_ADMINTOKEN>`）。 |
| `POST /api/webhooks/sponsor` | 校验 `X-Webhook-Signature` HMAC-SHA256（`PROKEY_WEBHOOKSECRET`），接收爱发电 / LemonSqueezy / Polar.sh / 通用赞助 Webhook 事件自动签发/续期/吊销 Pro Key。 |
| `GET /api/basic-info` | 返回已加载字体 `families`、内置主题 `themes`、已注册地图 `maps`、支持类型 `chart_types`、版本号以及 `diagram_languages` / `source_formats`。 |
| `GET /api/examples` | 返回后端统一示例库（129 个已验证示例：73 个图表变体 + 29 个 Mermaid + 17 个架构与 DSL 图表 + 10 个工程源格式）。 |
| `GET /api/sources/formats` | 返回全部 10 种确定性工程源格式转译器说明与最小示例。 |
| `POST /api/sources/convert` | 将 `sql_ddl`、`open_api`、`json_schema`、`graphql_sdl`、`protobuf`、`markdown_outline`、`json`、`cargo_metadata`、`go_mod_graph`、`package_lock` 确定性转译为 Mermaid 或 DOT；支持 JSON 请求体 `{"format", "input"}` 或 `?format=<slug>` 传原始文本（适合 OpenAPI 等本身为 JSON 的输入），传 `render=<svg\|pdf\|png\|...>` 可直接返回渲染结果。 |
| `GET /api/fonts/default` | 返回内嵌 `Roboto` 字体文件，用于保证浏览器 SVG 文本与服务端排版一致。 |
| `GET /llms.txt` / `GET /llms-full.txt` | 随服务端实时状态自动生成的 Markdown 服务指南与完整 JSON/Mermaid 参考文档。 |
| `GET /ping` | 轻量进程存活检查（返回 `pong`）。 |
| `POST /mcp` | 无状态 Streamable HTTP MCP 接口。 |

### 调用示例

```bash
# 生成 2x 高清 PNG 柱状图
curl -sX POST 'http://127.0.0.1:5000/api/charts/png?scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"bar","theme":"grafana","x_axis_data":["Mon","Tue","Wed"],"series_list":[{"name":"Visits","data":[120,185,154]}]}' \
  -o chart.png

# 通过 `/api/charts/svg` 直接将 `go mod graph` 渲染为依赖图 SVG
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"go_mod_graph","title_text":"Go Modules","source":"example.com/app github.com/gin-gonic/gin@v1.10.0\ngithub.com/gin-gonic/gin@v1.10.0 golang.org/x/net@v0.34.0"}' \
  -o gomod.svg

# 创建可分享短链
curl -sX POST 'http://127.0.0.1:5000/api/charts/short-links?format=png&scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"pie","rose_type":false,"series_list":[{"name":"Direct","data":[42]},{"name":"Search","data":[58]}]}'
```

## 渲染参数、默认规范化与 Pro 分层

所有 HTTP 渲染接口与 `GET /api/charts` 默认开启确定性入参修复（`CHARTS_DEFAULTREPAIR=true`，可通过 `?repair=true|false` 按请求覆盖），并在省略 `font_family` 且存在中文等 CJK 字符时自动注入 `CHARTS_DEFAULTCJKFONT` 或 `Noto Sans SC`（否则取首个非 `Roboto` 已加载字体），触发时通过 `X-Charts-Applied-Fixes` 与 `X-Charts-Auto-Font` 响应头透出。`POST /api/charts/validate` 保持严格不修复：未知字段（带拼写提示）、类型错误、未知枚举或尺寸超限都会直接返回明确校验错误。

HTTP 接口与 `/mcp` 均支持可选 **Pro Key**（通过 `Authorization: Bearer <key>`、`X-Pro-Key: <key>` 或 `?key=<key>` 传入）：免费档默认叠加低对比角落 `vicanso` 矢量水印角标（`WATERMARK_ENABLED=true`），受 `60` RPM、`1 MiB` JSON 与 `24h` 短链 TTL 上限约束；有效 Pro Key 可去除水印，并解锁 `600` RPM、`4 MiB` JSON、默认 `30d` / 最长 `90d` 短链、固定短链原地刷新（`PUT /api/charts/short-links/{id}` / `short_link_id`）、无状态白标署名（`watermark_text` / 报表 `footer_text`，最长 64 单行字符；自建 `--no-watermark` 实例免密钥可用）与 Signed URL 签发能力。

- **`type`**（共 41 类，省略或为空时默认 `"bar"`，另支持 10 种工程源格式）：`bar`、`horizontal_bar`、`line`、`pie`、`radar`、`scatter`、`candlestick`、`table`、`heatmap`、`funnel`、`waterfall`、`calendar`、`gauge`（别名 `guage`）、`treemap`、`box_plot`（箱线 / 小提琴 / 山脊图）、`sunburst`（旭日 / 冰柱 / 火焰图）、`sankey`、`tree`、`graph`、`parallel`、`theme_river`、`histogram`、`polar_bar`、`chord`、`gantt`、`stat`、`timeline`、`word_cloud`、`map`、`lines`、`bullet`、`venn`、`multi`（别名 `multi_chart`），8 种图语言：`mermaid`、`dot`（`graphviz`）、`c4`（`structurizr`）、`d2`、`dbml`、`plantuml`（`puml`、`plant_uml`）、`wavedrom`（`wave_drom`）、`svgbob`（`bob`），以及 10 种工程源格式（`sql_ddl`、`markdown_outline`、`json`、`open_api`、`json_schema`、`graphql_sdl`、`protobuf`、`cargo_metadata`、`go_mod_graph`、`package_lock`，或使用 `{"type":"source","format":"<slug>","source"|"input":...}`）。
- **`axis_precision` / `value_precision`**：可选整数（`0`–`20`），分别控制 `y_axis_configs` / `parallel` 平行坐标轴刻度（`axis_precision`）以及 `gauge` 仪表盘指标数值（`value_precision`）的小数位数。
- **`theme`**：支持 10 种内置主题：`light`、`dark`、`ant`、`vintage`、`shine`、`walden`、`westeros`、`chalk`、`grafana`、`shadcn`（以及通过 `CHARTS_THEME_<name>` 注册的自定义主题），也支持直接传入内联主题覆盖对象（`{ "extends"?: "<name>", ... }`）。
- **`dark_theme`**：可选内置主题名或内联主题对象，在 SVG 中嵌入 `@media (prefers-color-scheme: dark)` 规则实现浅/深色自适应。
- **`scale`**：位图或 PDF 的缩放倍率，范围 `1.0`–`4.0`（`svg` 会忽略）。HTTP API 与 MCP `pdf` 默认 `1.0`，MCP 与 Web 工作台位图默认 `2.0`，缩放后边长仍受 `LIMITS_MAXCANVASSIDE` 限制（PDF 同时受 `14400` pt 上限约束）。
- **`quality`**：范围 `0`–`100`（默认 `0`）。对 **PNG**：`0` 保持无损 32-bit RGBA PNG，`1`–`100` 使用 `charts-rs` 内置 8-bit 调色板量化（`16`–`256` 色，含精确调色板快速路径、NeuQuant 与透明通道 `tRNS`）；对 **JPEG**：透明像素自动与白底合成且 `0` 默认质量 `92`；对 **AVIF**：`0` 默认质量 `90`（速度预设 `9`）；**WebP** 为无损编码。
- **`compact`**：设为 `true` 时压缩 SVG（去空白、相对路径、合并网格线，画面不变体积缩小约 20–30%；位图输出会先压缩 SVG 再栅格化）。
- **`sketch`**：设为 `true` 或 `{"roughness", "seed", "font_family"}` 时为任意图表开启手绘草图渲染风格。
- **`animation`**：设为 `true` 或 `{"duration_ms", "stagger_ms", "easing"}` 可为全部 41 类图表（32 种核心图表、`multi` 与 8 种图语言）开启 SVG 入场动画。
- **`text_as_paths`**：设为 `true` 时将 SVG 文本转为矢量 `<path>` 轮廓，脱离客户端字体依赖保持一致显示。
- **`tooltip_show`**：设为 `true` 时嵌入交互式 SVG 悬停提示（tooltip）。
- **`font_family`**：默认 `Roboto`。未注册字体会静默回退到 `Roboto` 测量文字宽度；包含中文等 CJK 字符时，请显式指定已加载的中文字体（如 `"Noto Sans SC"`）。
- **`geo_json`**：`map` 与 `lines` 支持直接传入 GeoJSON 对象或预注册地图名（内置 `"demo"`，或通过 `CHARTS_MAP_PATH` 加载）。
- **`texts`**：在图表任意位置叠加文字、来源标注或水印（`reserve: true` 时预留边距空间）。

全部 41 类图表的图库与完整字段表，请访问运行中服务的 `GET /llms-full.txt`，或查阅主仓 [`charts-rs/docs/gallery.md`](https://github.com/vicanso/charts-rs/blob/main/docs/gallery.md) 与 [`charts-rs/docs/json-zh.md`](https://github.com/vicanso/charts-rs/blob/main/docs/json-zh.md)。

## Mermaid 图表支持

`type: "mermaid"` 无需 Puppeteer 或 Chromium，纯 Rust 支持 **26 种规范图** 与 **10 个别名**：

- **规范图**：`flowchart`、`sequenceDiagram`、`stateDiagram-v2`、`classDiagram`、`erDiagram`、`mindmap`、`quadrantChart`、`pie`、`gantt`、`sankey-beta`、`xychart-beta`、`radar-beta`、`treemap-beta`、`timeline`、`packet-beta`、`kanban`、`gitGraph`、`block-beta`、`architecture-beta`、`journey`、`requirementDiagram`、`C4Context`、`C4Container`、`C4Component`、`C4Dynamic`、`C4Deployment`
- **别名**：`graph` → `flowchart`、`stateDiagram` → `stateDiagram-v2`、`classDiagram-v2` → `classDiagram`、`sankey` → `sankey-beta`、`xychart` → `xychart-beta`、`radar` → `radar-beta`、`treemap` → `treemap-beta`、`packet` → `packet-beta`、`block` → `block-beta`、`architecture` → `architecture-beta`
- **主题变量与手绘**：支持 frontmatter `theme: base` + `themeVariables`（或 JSON `"theme_variables"` 覆盖）以及手绘模式 `look: handDrawn` / `handDrawnSeed`（或 JSON `"sketch"`）。
- **超链接安全策略（`allow_links`）**：HTTP 接口默认 `true`（仅放行 `http://`、`https://`、`mailto:` 与相对路径，拦截 `javascript:`/`data:`）；MCP 工具 `render_diagram` 与 `render_chart("mermaid")` 为安全起见默认 `false`。

```json
{
  "type": "mermaid",
  "theme": "grafana",
  "source": "flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"
}
```

## 纯 Rust 图语言与工程源格式转译

除 `mermaid` 与 Graphviz `dot` 外，服务内置支持 6 种新图语言（统一受 `LIMITS_MAXDIAGRAMSOURCE` 默认 `65536` 字节限制，MCP 中 `allow_links` 一律默认 `false`）：

- **`c4`**：支持 Structurizr DSL（`workspace`）、Mermaid C4（`C4Context`..`C4Deployment`）与 PlantUML C4 宏
- **`d2`**：声明式架构/容器/`sql_table`/`class`/鸦爪关系线与 21 种形状
- **`dbml`**：`Table`、`Ref`、`Enum`、`TableGroup`、`Project` 与联合索引
- **`plantuml`**：时序、类图、现代活动图（泳道/fork）、状态机、组件/部署、`@startmindmap`、`@startwbs`、`@startgantt`
- **`wavedrom`**：WaveJSON 数字信号时序波形（`signal`）与硬件寄存器位域（`reg`）
- **`svgbob`**：ASCII 与 Unicode 制表符框图自动矢量化为 SVG

10 种工程源格式转译（可通过 `GET /api/sources/formats`、`POST /api/sources/convert`、MCP `convert_source` 转译，也可直接以 `"type": "<slug>"` 或 `{"type": "source", "format": "<slug>", "source"|"input": ...}` 提交给 `/api/charts/*` 与 `/api/charts/short-links` 渲染）：
`sql_ddl` → Mermaid `erDiagram`；`markdown_outline` / `json` → Mermaid `mindmap`；`open_api` / `json_schema` / `graphql_sdl` / `protobuf` → Mermaid `classDiagram`；`cargo_metadata` / `go_mod_graph` / `package_lock` → Graphviz DOT `digraph`。

## MCP Server（`/mcp`）

服务在 `/mcp` 提供无状态 Streamable HTTP MCP 接口，支持可选 Pro Key 鉴权（`Authorization: Bearer <key>`、`X-Pro-Key: <key>` 或 `/mcp?key=<key>`，非法或过期密钥返回 HTTP `401`）与分级限流，暴露 9 个工具与 11 个资源/模板：

- **工具（9 个）**：`list_chart_types`、`get_chart_schema`（`essential` / `full`）、`validate_chart`（严格校验）、`render_chart`（内联输出或 `output: "short_link"`）、`validate_diagram`（严格校验）、`render_diagram`（支持主题名或内联 `theme` / `dark_theme` 对象、`text_as_paths`、`animation` 及 `output: "short_link"`）、`render_report`（Markdown 多图报表输出 A4 矢量 PDF、连续长图 PNG/SVG、JPEG、WebP 或 `output: "short_link"`）、`render_template`（绑定内置预设或内联 JSON/Markdown 模板并输出内联结果或短链）、`convert_source`（MCP 位图输出默认 `png`、`scale: 2`，同时支持 `jpeg`、`webp`、`svg` 及以 `application/pdf` 内嵌二进制资源返回的矢量 `pdf`，`pdf` 默认 `scale: 1`）。
- **资源与模板（11 个）**：`charts://themes`、`charts://fonts`、`charts://maps`、`charts://diagrams`、`charts://sources`、`charts://mermaid/capabilities`、`charts://selection-guide`、`charts://llms.txt`、`charts://llms-full.txt`、`charts://examples/{type}`、`charts://examples/mermaid/{diagram}`。

在 Claude Code 中或 `.mcp.json` 中接入（可附带 `Authorization: Bearer <Pro Key>` 或 `/mcp?key=<Pro Key>` 启用去水印与 90d 短链）：

```bash
claude mcp add --transport http charts http://127.0.0.1:5000/mcp
```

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
