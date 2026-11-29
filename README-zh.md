# charts-rs-web

[English](./README.md) · [在线试用](https://charts.vicanso.dev/) · [charts-rs](https://github.com/vicanso/charts-rs)

基于 [`charts-rs`](https://github.com/vicanso/charts-rs) 的**纯 Rust 图表与 Mermaid 渲染服务、Web 工作台及 MCP Server**。无需无头浏览器或 Node.js 运行时，即可将 **30 类图表**（28 种核心图表 + `multi` 多图拼合 + `mermaid`）与 **13 种 Mermaid 规范图** 渲染输出为 **SVG、PNG、JPEG、WebP 或 AVIF**。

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

- **零浏览器依赖**：纯 Rust 完成 SVG 生成与位图栅格化编码（`SVG`、`PNG`、`JPEG`、`WebP`、`AVIF`），支持高分屏缩放倍率 `scale`（`1`–`4`）与编码质量控制。
- **30 类图表 + 13 种 Mermaid 图**：涵盖柱状图、折线图、饼图、散点图、蜡烛图、热力图、雷达图、子弹图、桑基图、和弦图、矩形树图、旭日图、甘特图、GeoJSON 地图/流向线、带迷你图的表格、`MultiChart` 组合画布以及 13 种 Mermaid 图表引擎。
- **Web 工作台与图库**：内置 React + Monaco 编辑器，提供 74 个示例（60 个图表变体 + 14 个 Mermaid 示例），支持 `Mermaid` / `JSON` 双编辑模式、明暗主题同步及一键短链分享（`/s/{id}` 与 `/?s={id}`）。
- **无状态 MCP Server（`/mcp`）与 LLM 文档（`/llms.txt`、`/llms-full.txt`）**：Streamable HTTP MCP 提供 6 个工具与 8 个 `charts://` 资源/模板，内置 JSON Schema 与结构化预校验。
- **可插拔短链存储**：默认使用有界内存 TTL 存储；支持切换至 **Redis**（单机 / TLS / Cluster）按 TTL 过期，或通过纯 Rust **SQLx** 连接 **PostgreSQL / MySQL** 实现永久存储。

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

# 渲染 Mermaid 流程图为 SVG
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"mermaid","source":"flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"}' \
  -o flow.svg

# 通过 Claude Code 一行接入 MCP
claude mcp add --transport http charts http://127.0.0.1:5000/mcp
```

## 文档导航

| | |
|---|---|
| [HTTP 与 MCP 接口](./docs/api-zh.md) | 全部 HTTP 接口、渲染参数、Mermaid 能力、错误格式与 `/mcp` 接入说明 |
| [部署、存储与配置](./docs/deployment-zh.md) | Memory / Redis / SQLx（PostgreSQL & MySQL）短链后端、手工建表 SQL、字体/地图与全部环境变量 |
| [图表与 Mermaid 一览](https://github.com/vicanso/charts-rs/blob/main/docs/gallery.md) | 全部图表类型、变体与 Mermaid 效果展示 |
| [JSON 参数参考](https://github.com/vicanso/charts-rs/blob/main/docs/json-zh.md) | 每类图表的完整字段说明（也可访问运行中服务的 `GET /llms-full.txt` 获取） |

## 开源协议

本项目基于 [Apache-2.0 协议](./LICENSE) 开源。
