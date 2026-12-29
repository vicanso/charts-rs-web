# charts-rs-web

[English](./README.md) · [在线试用](https://charts.vicanso.dev/) · [charts-rs](https://github.com/vicanso/charts-rs)

基于 [`charts-rs`](https://github.com/vicanso/charts-rs) 的**纯 Rust 图表与架构图渲染服务、Web 工作台及 MCP Server**。无需无头浏览器或 Node.js 运行时，即可将 **41 类图表**（32 种核心图表 + `multi` 多图拼合 + 8 种纯 Rust 图语言：`mermaid`、`dot`、`c4`、`d2`、`plantuml`、`dbml`、`wavedrom`、`svgbob`）、**26 种 Mermaid 规范图**，以及 **10 种工程源格式转译**（`sources`）渲染输出为 **SVG、PDF、PNG、JPEG、WebP 或 AVIF**。

[![Apache licensed](https://img.shields.io/badge/license-apache2-blue.svg)](./LICENSE)
[![Docker Image](https://img.shields.io/docker/pulls/vicanso/charts-rs-web.svg)](https://hub.docker.com/r/vicanso/charts-rs-web)
[![Build & Publish](https://github.com/vicanso/charts-rs-web/actions/workflows/publish.yml/badge.svg?branch=main)](https://github.com/vicanso/charts-rs-web/actions/workflows/publish.yml)

<p align="center">
  <img src="./images/gallery.png" alt="charts-rs-web 图库示例（涵盖各类统计图表与 Mermaid 图表）">
</p>

<p align="center">
  <img src="./images/workbench-mermaid.png" alt="charts-rs-web 工作台编辑与预览 Mermaid 图表">
</p>

## 核心特性

- **零浏览器依赖**：纯 Rust 完成 SVG 生成、矢量 PDF 导出（`application/pdf`）与位图栅格化编码（`SVG`、`PDF`、`PNG`、`JPEG`、`WebP`、`AVIF`），支持缩放倍率 `scale`（`1`–`4`）与编码质量控制。
- **41 类图表 + 8 种图语言 + 10 种源格式转译**：涵盖柱状/棒棒糖/哑铃图、折线/斜率图、饼图、散点图、蜡烛图、箱线/小提琴/山脊图、热力图、雷达图、指标卡、时间轴、子弹图、词云图、韦恩图、桑基图、和弦图、矩形树图、旭日/冰柱/火焰图、甘特图、GeoJSON 地图/气泡/流向线、表格迷你图、`MultiChart` 网格组合、手绘 `sketch` 风格、自适应 `dark_theme`、`text_as_paths` 与 SVG `animation` 动画、26 种 Mermaid 图（含 Mermaid C4、`journey` 与 `requirementDiagram`）、Graphviz DOT（`digraph`/`graph`）、C4（Structurizr/Mermaid/PlantUML）、D2、DBML、PlantUML、WaveDrom、svgbob，以及 SQL DDL、OpenAPI、JSON Schema、GraphQL SDL、Protobuf、Markdown、JSON、Cargo、Go、npm lock 等确定性转译。
- **Web 工作台与图库**：内置 React + Monaco 编辑器，提供 129 个示例（73 个图表变体 + 29 个 Mermaid + 17 个架构与 DSL 图表 + 10 个工程源格式），支持全 8 种 DSL 与 10 种工程源格式的源码 / `JSON` 双编辑模式、一键源格式转译导入、**工作流接入**弹窗（`localStorage` 持久化 Pro Key、cURL、Dify/Coze OpenAPI、n8n、飞书/企微卡片一键复制）、明暗主题同步及短链分享（`/s/{id}` 与 `/?s={id}`）。
- **默认入参规范化、多图 Markdown 报表与模板引擎**：含中文时自动匹配 CJK 默认字体（`CHARTS_DEFAULTCJKFONT` / `Noto Sans SC`）并默认执行确定性入参修复（保留严格只读校验接口 `POST /api/charts/validate`）；内置无状态多图 Markdown 报表引擎（`POST /api/reports/render` 输出多页 A4 矢量 PDF 或长图）与类型安全预设模板系统（`GET /api/presets`、`POST /api/templates/render`）。
- **无状态 MCP Server（`/mcp`）、OpenAPI（`/openapi.json`）与 LLM 文档（`/llms.txt`）**：Streamable HTTP MCP 支持可选 Pro Key 鉴权与限流，提供 9 个工具（`list_chart_types`、`get_chart_schema`、`validate_chart`、`render_chart`、`validate_diagram`、`render_diagram`、`render_report`、`render_template`、`convert_source`，均支持 `output: "short_link"`）与 11 个 `charts://` 资源/模板，并提供面向 Dify / Coze / FastGPT / GPT Actions 的 OpenAPI 3.1.0 描述文件。
- **开源免费 + 个人独立 Pro 分层**：未携带密钥的免费请求默认附带低对比 `vicanso` 矢量水印角标与 24h 短链 TTL 上限；配置并传入 **Pro Key**（`Authorization: Bearer`、`X-Pro-Key`、`?key=`）可去除水印或自定义白标署名（`watermark_text` / 报表 `footer_text`；自建 `--no-watermark` 实例免密钥开放）、通过 `PUT /api/charts/short-links/{id}`（或 `short_link_id`）创建/原地刷新固定短链、签发无状态 HMAC **Signed URL**（`POST /api/charts/signed-url`）、将 **Memory / Redis / PostgreSQL / MySQL** 短链延长至 90d 并解锁更高限流与 4 MiB 负载上限。

## 快速开始

使用 Docker 一键运行（已预置 `Noto Sans SC` 中文字体与前端静态资源）：

```bash
docker run -d --restart=always \
  -p 5000:5000 \
  --name charts-rs-web \
  vicanso/charts-rs-web
```

打开 `http://127.0.0.1:5000` 访问 Web 工作台与图库，也可直接调用 HTTP 接口或接入 MCP：

```bash
# 生成 2x 高清 PNG 柱状图
curl -sX POST 'http://127.0.0.1:5000/api/charts/png?scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"bar","theme":"grafana","x_axis_data":["Mon","Tue","Wed"],"series_list":[{"name":"Visits","data":[120,185,154]}]}' \
  -o chart.png

# 生成矢量 PDF 柱状图
curl -sX POST http://127.0.0.1:5000/api/charts/pdf \
  -H 'Content-Type: application/json' \
  -d '{"type":"bar","theme":"grafana","x_axis_data":["Mon","Tue","Wed"],"series_list":[{"name":"Visits","data":[120,185,154]}]}' \
  -o chart.pdf

# 渲染 Mermaid 流程图为 SVG
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"mermaid","source":"flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"}' \
  -o flow.svg

# 渲染 D2 系统架构图为 SVG
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"d2","source":"direction: right\nweb -> api: HTTPS\napi -> db: SQL"}' \
  -o arch.svg

# 直接通过 `/api/charts/svg` 渲染 `go mod graph` 依赖图（全部 10 种源格式均支持 `/api/charts/*` 与短链）
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"go_mod_graph","source":"example.com/app github.com/gin-gonic/gin@v1.10.0"}' \
  -o gomod.svg

# 将 SQL DDL 一键转译并渲染为 Mermaid ER 图 SVG
curl -sX POST 'http://127.0.0.1:5000/api/sources/convert?format=sql_ddl&render=svg' \
  --data-binary 'CREATE TABLE users (id INT PRIMARY KEY); CREATE TABLE orders (id INT PRIMARY KEY, user_id INT REFERENCES users(id));' \
  -o er.svg

# 通过 Claude Code 一行接入 MCP
claude mcp add --transport http charts http://127.0.0.1:5000/mcp
```

## 文档导航

| | |
|---|---|
| [HTTP 与 MCP 接口](./docs/api-zh.md) | 全部 HTTP 接口、渲染参数、Mermaid 能力、错误格式与 `/mcp` 接入说明 |
| [部署、存储与配置](./docs/deployment-zh.md) | Memory / Redis / SQLx（PostgreSQL & MySQL）短链后端、手工建表 SQL、字体/地图与全部环境变量 |
| [图表与图语言一览](https://github.com/vicanso/charts-rs/blob/main/docs/gallery.md) | 全部图表类型、变体及各类图语言效果展示 |
| [JSON 参数参考](https://github.com/vicanso/charts-rs/blob/main/docs/json-zh.md) | 每类图表的完整字段说明（也可访问运行中服务的 `GET /llms-full.txt` 获取） |

## 开源协议

本项目基于 [Apache-2.0 协议](./LICENSE) 开源。
