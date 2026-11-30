# HTTP 与 MCP 接口

[English](./api.md) · [返回首页](../README-zh.md)

## HTTP 接口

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
| `GET /api/examples` | 返回后端统一示例库（94 个已验证示例：70 个图表变体 + 22 个 Mermaid + 2 个 DOT）。 |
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

# 创建可分享短链
curl -sX POST 'http://127.0.0.1:5000/api/charts/short-links?format=png&scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"pie","rose_type":false,"series_list":[{"name":"Direct","data":[42]},{"name":"Search","data":[58]}]}'
```

## 渲染参数与严格校验

所有图表 JSON 参数在渲染前均会执行严格校验：未知字段（带拼写相近提示）、类型错误、未知枚举或尺寸超限都会直接返回 HTTP `400` JSON `{ "message", "category", "code", "status", "extra" }`，不会静默忽略。

- **`type`**（共 34 类，省略或为空时默认 `"bar"`）：`bar`、`horizontal_bar`、`line`、`pie`、`radar`、`scatter`、`candlestick`、`table`、`heatmap`、`funnel`、`waterfall`、`calendar`、`gauge`（别名 `guage`）、`treemap`、`box_plot`、`sunburst`、`sankey`、`tree`、`graph`、`parallel`、`theme_river`、`histogram`、`polar_bar`、`chord`、`gantt`、`stat`、`timeline`、`word_cloud`、`map`、`lines`、`bullet`、`mermaid`、`dot`、`multi`（别名 `multi_chart`）。
- **`theme`**：支持 10 种内置主题：`light`、`dark`、`ant`、`vintage`、`shine`、`walden`、`westeros`、`chalk`、`grafana`、`shadcn`（以及通过 `CHARTS_THEME_<name>` 注册的自定义主题）。
- **`scale`**：位图缩放倍率，范围 `1.0`–`4.0`（`svg` 会忽略）。HTTP API 默认 `1.0`，MCP 与 Web 工作台默认 `2.0`，缩放后像素边长仍受 `LIMITS_MAXCANVASSIDE` 限制。
- **`quality`**：范围 `0`–`100`（默认 `0`）。对 **PNG**：`0` 保持无损 32-bit RGBA PNG，`1`–`100` 使用 NeuQuant 减色（64–256 色、deflate 1–9）；对 **JPEG / AVIF**：`0` 分别使用默认质量 `92` / `90`；**WebP** 为无损编码。
- **`compact`**：设为 `true` 时压缩 SVG（去空白、相对路径、合并网格线，画面不变体积缩小约 20–30%；位图输出会先压缩 SVG 再栅格化）。
- **`sketch`**：设为 `true` 或 `{"roughness", "seed", "font_family"}` 时为任意图表开启手绘草图渲染风格。
- **`font_family`**：默认 `Roboto`。未注册字体会静默回退到 `Roboto` 测量文字宽度；包含中文等 CJK 字符时，请显式指定已加载的中文字体（如 `"Noto Sans SC"`）。
- **`geo_json`**：`map` 与 `lines` 支持直接传入 GeoJSON 对象或预注册地图名（内置 `"demo"`，或通过 `CHARTS_MAP_PATH` 加载）。
- **`texts`**：在图表任意位置叠加文字、来源标注或水印（`reserve: true` 时预留边距空间）。

全部 34 类图表的图库与完整字段表，请访问运行中服务的 `GET /llms-full.txt`，或查阅主仓 [`charts-rs/docs/gallery.md`](https://github.com/vicanso/charts-rs/blob/main/docs/gallery.md) 与 [`charts-rs/docs/json-zh.md`](https://github.com/vicanso/charts-rs/blob/main/docs/json-zh.md)。

## Mermaid 图表支持

`type: "mermaid"` 无需 Puppeteer 或 Chromium，纯 Rust 支持 **19 种规范图** 与 **10 个别名**：

- **规范图**：`flowchart`、`sequenceDiagram`、`stateDiagram-v2`、`classDiagram`、`erDiagram`、`mindmap`、`quadrantChart`、`pie`、`gantt`、`sankey-beta`、`xychart-beta`、`radar-beta`、`treemap-beta`、`timeline`、`packet-beta`、`kanban`、`gitGraph`、`block-beta`、`architecture-beta`
- **别名**：`graph` → `flowchart`、`stateDiagram` → `stateDiagram-v2`、`classDiagram-v2` → `classDiagram`、`sankey` → `sankey-beta`、`xychart` → `xychart-beta`、`radar` → `radar-beta`、`treemap` → `treemap-beta`、`packet` → `packet-beta`、`block` → `block-beta`、`architecture` → `architecture-beta`
- **主题变量与手绘**：支持 frontmatter `theme: base` + `themeVariables`（或 JSON `"theme_variables"` 覆盖）以及手绘模式 `look: handDrawn` / `handDrawnSeed`（或 JSON `"sketch"`）。
- **超链接安全策略（`allow_links`）**：HTTP 接口默认 `true`（仅放行 `http://`、`https://`、`mailto:` 与相对路径，拦截 `javascript:`/`data:`）；MCP 工具 `render_mermaid` 与 `render_chart("mermaid")` 为安全起见默认 `false`。

```json
{
  "type": "mermaid",
  "theme": "grafana",
  "source": "flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"
}
```

## Graphviz DOT 支持

`type: "dot"` 纯 Rust 渲染 Graphviz DOT 有向图（`digraph`，基于分层 Sugiyama 引擎，支持 `rankdir`、`rank=same`、嵌套 `subgraph cluster_*`、`record`/`Mrecord`、HTML-like `<table>` `:port` 端口锚点、正交/样条/折线路由及 `constraint=false` 跨边）与无向/力导向图（`graph`、`layout=neato|fdp|circo`）：

- **超链接安全策略（`allow_links`）**：HTTP 与 MCP 均默认 `false`（必须显式设置 `"allow_links": true` 才输出安全的 `http://`、`https://`、`mailto:` 或相对 `<a href>` 链接）。
- **大小上限与样式**：`source` 最大字节数受 `LIMITS_MAXDOTSOURCE` 限制（默认 `65536`），同样支持 `theme`、`font_family`、`title_*`、`texts`、`compact` 与 `sketch`。

```json
{
  "type": "dot",
  "source": "digraph { rankdir=LR; Client -> Gateway -> Database; }"
}
```

## MCP Server（`/mcp`）

服务在 `/mcp` 提供无状态 Streamable HTTP MCP 接口，供 AI 助手发现能力、校验参数并直接生成图表、Mermaid 与 Graphviz DOT：

- **工具（8 个）**：`list_chart_types`、`get_chart_schema`（`essential` / `full`）、`validate_chart`、`render_chart`、`validate_mermaid`、`render_mermaid`、`validate_dot`、`render_dot`（MCP 位图输出默认 `png`、`scale: 2`）。
- **资源与模板（8 个）**：`charts://themes`、`charts://fonts`、`charts://maps`、`charts://mermaid/capabilities`、`charts://llms.txt`、`charts://llms-full.txt`、`charts://examples/{type}`、`charts://examples/mermaid/{diagram}`。

在 Claude Code 中或 `.mcp.json` 中接入：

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
