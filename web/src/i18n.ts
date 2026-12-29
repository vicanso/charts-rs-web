export type Lang = "zh" | "en";

/** The language of the visitor's browser: Chinese for any zh locale, English otherwise. */
export function detectLang(): Lang {
  const languages = navigator.languages?.length
    ? navigator.languages
    : [navigator.language];
  return (languages[0] || "").toLowerCase().startsWith("zh") ? "zh" : "en";
}

const zh = {
  githubTooltip: "在 GitHub 查看 charts-rs",
  tabWorkbench: "工作台",
  tabGallery: "图库",
  format: "格式",
  scale: "倍图",
  scaleTooltip: "位图渲染倍率（2× / 3× 适配高分屏）",
  theme: "主题",
  font: "字体",
  run: "运行",
  runTooltip: "运行渲染",
  copyLink: "复制链接",
  copyLinkTooltip: "复制可分享的预览 URL",
  mcpTooltip: "查看 MCP 接入说明",
  switchLang: "EN",
  switchLangTooltip: "Switch to English",
  themeLightTooltip: "切换到浅色界面",
  themeDarkTooltip: "切换到深色界面",
  splitHorizontalTooltip: "切换为左右分屏",
  splitVerticalTooltip: "切换为上下分屏",
  examplesDrawerTooltip: "展开或收起示例目录",

  gallery: "图表图库",
  galleryHeading: "全部图表与架构 DSL 示例",
  galleryLead: "点击任意卡片即可载入工作台进行实时编辑与导出",
  backToWorkbench: "返回工作台",
  categoryAll: "全部",
  searchPlaceholder: "搜索图表名称、类型或用途…",
  galleryEmpty: "无匹配结果，试试其它关键词",
  loadingExamples: "正在加载图库示例…",
  loadExamplesFailed: "图库加载失败",

  categoryFeatured: "精选",

  preview: "图表预览",
  renderTimeTitle: "最近一次渲染耗时",
  outputSizeTitle: "响应体大小",
  rendering: "渲染中",
  ready: "就绪",
  jsonError: "JSON 错误",
  fit: "适应",
  fitTooltip: "适应窗口",
  actualSizeTooltip: "实际尺寸 100%",
  copy: "复制",
  copySvgTooltip: "复制 SVG 源码",
  copyImageTooltip: "复制图片",
  download: "下载",
  downloadTooltip: "下载当前图表",
  generating: "生成中…",
  emptyTitle: "选择一个示例开始",

  jsonOptions: "JSON 配置",
  mermaidSource: "Mermaid 源码",
  dotSource: "DOT 源码",
  editorModeMermaid: "Mermaid",
  editorModeDot: "DOT",
  editorModeJson: "JSON",
  mermaidModeTooltip: "在纯文本 Mermaid 源码与完整 JSON 配置之间切换",
  dotModeTooltip: "在纯文本 DOT 源码与完整 JSON 配置之间切换",
  sourceModeTooltip: "在原始图语言源码与完整 JSON 配置之间切换",
  importSource: "转译导入",
  importSourceTooltip:
    "从 SQL DDL、OpenAPI、Protobuf、GraphQL 等源格式转译为图表",
  importSourceTitle: "从工程源格式转译为图表",
  importSourceLead:
    "将结构化文本或 JSON 确定性转译为 Mermaid 或 Graphviz DOT 源码，可直接加载到工作台预览与编辑。",
  sourceFormatLabel: "源格式",
  loadSample: "填入示例",
  sourceInputPlaceholder:
    "在此粘贴 SQL DDL、OpenAPI JSON、JSON Schema、GraphQL SDL、Protobuf、Markdown 大纲或依赖锁文件内容…",
  convertAndPreview: "转译并预览",
  convertSuccess: "已转译为",
  convertFailed: "源格式转译失败",
  sourceEmptyWarning: "请先粘贴要转译的内容",
  parseError: "解析失败",
  resizeEditor: "拖拽调整分屏尺寸",
  compactOn: "压缩",
  compactOff: "原始",
  compactTooltip: "压缩 SVG：去掉空白、合并路径，画面不变，体积更小",
  simpleOn: "简化",
  simpleOff: "完整",
  simpleTooltip: "简化模式只保留常用字段",
  editorCollapse: "收起",
  editorExpand: "展开编辑器",

  invalidJson: "JSON 解析失败",
  renderFailed: "图表生成失败",
  linkCopied: "预览地址已复制到剪贴板",
  shortLinkCopied: "短链已复制到剪贴板",
  shortLinkExpired: "短链不存在或已过期，已切换回默认示例",
  copyFailed: "复制失败",
  nothingToCopy: "暂无可复制的图表",
  svgCopied: "SVG 源码已复制",
  imageCopied: "图片已复制到剪贴板",
  copyImageUnsupported: "当前浏览器不支持复制图片，请使用下载",
  copyPdfUnsupported: "PDF 暂不支持复制到剪贴板，请使用下载",
  noSvgToDownload: "暂无 SVG 可下载",
  noImageToDownload: "暂无图片可下载",

  mcpTitle: "MCP 接入",
  mcpLead:
    "通过 MCP（Streamable HTTP）让 LLM 直接调用本服务生成 41 类图表（含 8 种纯 Rust 图语言与 26 种 Mermaid 图），以及 10 种工程源格式转译，可返回 PNG、JPEG、WebP 图片、矢量 PDF 或 SVG 文本。",
  mcpEndpoint: "服务地址",
  mcpEndpointCopied: "MCP 地址已复制",
  mcpTools: "工具（Tools）",
  mcpToolList:
    "列出 41 种图表类型、8 种图语言、10 种源格式转译器、变体选图指南、主题、已加载字体与已注册地图。",
  mcpToolSchema:
    "获取指定图表的 JSON Schema（essential/full）、图语言能力（diagram_capabilities）与验证示例（Mermaid 含全部 26 种规范图，含 C4）。",
  mcpToolValidate:
    "按 Schema、RenderLimits 与图语言语法预校验 JSON 参数，一次返回最多 50 条结构化错误及字体提示。",
  mcpToolRender:
    "按 chart_type、options、format（默认 png，支持 jpeg / webp / pdf / svg）与 scale（1–4，位图默认 2x、PDF 默认 1x）渲染图表，全部 8 种图语言默认关闭 allow_links。",
  mcpToolValidateDiagram:
    "按显式指定的图语言（mermaid / dot / dbml / wavedrom / svgbob / plantuml / c4 / d2）校验源码，返回带行号诊断与跨语言纠错建议。",
  mcpToolRenderDiagram:
    "直接从原始图语言源码渲染 8 种纯 Rust 图表（位图默认 2x，allow_links 默认关闭以保障安全）。",
  mcpToolConvertSource:
    "将 SQL DDL、OpenAPI、JSON Schema、GraphQL、Protobuf、Markdown、JSON、Cargo/Go/npm 依赖等 10 种格式确定性转译为 Mermaid / DOT，并可选一步渲染。",
  mcpResources: "资源（Resources）",
  mcpResourcesDesc:
    "提供 charts://themes、charts://fonts、charts://maps、charts://diagrams、charts://sources、charts://mermaid/capabilities、charts://llms.txt、charts://llms-full.txt、charts://examples/{type} 与 charts://examples/mermaid/{diagram}。",
  mcpCommandCopied: "命令已复制",
  mcpConfig: "JSON 配置（.mcp.json）",
  mcpConfigCopied: "配置已复制",
  mcpNote:
    "对不支持 MCP Resources 的客户端，list_chart_types 与 get_chart_schema 也会在工具结果中内嵌完整运行时信息与示例；渲染前会先执行结构化校验，便于模型一次修正所有参数。",
  workflow: "工作流接入",
  workflowTooltip:
    "配置 Pro Key，并一键导出当前图表为 cURL、Dify/Coze OpenAPI、n8n 或飞书/企微卡片",
  workflowTitle: "工作流接入与 Pro Key",
  workflowLead:
    "基于当前编辑器配置与输出格式即时生成接入片段，直接导入 Dify、Coze、n8n 或群机器人。",
  workflowProKeyLabel: "Pro Key（可选，仅保存在浏览器 localStorage）",
  workflowProKeyPlaceholder:
    "输入 ck_pro_... 可去除水印、创建/刷新固定短链、自定义角标并签发 Signed URL",
  workflowProKeyHint:
    "请求将自动携带 Authorization: Bearer <key>；留空使用免费档（带 vicanso 角标、24h 短链上限）。",
  workflowProKeyMissing: "签发 Signed URL 需要填写有效 Pro Key",
  workflowProKeyRequiredForFixed: "创建或刷新固定短链需要填写有效 Pro Key",
  workflowFixedIdInvalid: "固定短链 ID 需为 4~64 位字母、数字、下划线或短横线",
  workflowFixedIdLabel: "固定短链 ID（可选，Pro Key 原地刷新）",
  workflowFixedIdPlaceholder: "如 daily-kpi（留空则生成随机短链）",
  workflowWatermarkLabel: "自定义角标文案（可选，最长 64 字符）",
  workflowWatermarkPlaceholder: "如 Acme BI（留空则 Pro 无水印）",
  workflowMintShortLink: "生成短链并填入",
  workflowUpsertShortLink: "创建/刷新固定短链",
  workflowMintSignedUrl: "签发 Signed URL",
  workflowMintOk: "已生成真实地址并同步到下方模板",
  workflowTabCurl: "cURL",
  workflowTabOpenApi: "Dify / Coze OpenAPI",
  workflowTabN8n: "n8n HTTP Request",
  workflowTabCards: "飞书 / 企微卡片",
  workflowOpenApiUrl: "OpenAPI 3.1 Schema 地址",
  workflowOpenApiCopied: "OpenAPI URL 已复制",
  workflowOpenApiGuide:
    "在 Dify「自定义工具」或 Coze「通过 OpenAPI URL 创建插件」中填写上方地址；支持 renderChart、createShortLink、upsertShortLink、createSignedUrl、renderMarkdownReport 与 renderTemplate。",
  workflowCurlCopied: "cURL 命令已复制",
  workflowN8nCopied: "n8n JSON 已复制",
  workflowFeishuCard: "飞书 / Lark 互动卡片 JSON",
  workflowWecomCard: "企业微信机器人图文 / Markdown 卡片 JSON",
  workflowCardCopied: "卡片 JSON 已复制",
  workflowUrlPreviewNote:
    "所有代码段均随编辑器当前图表实时更新；点击上方「生成短链并填入」或「签发 Signed URL」可写入实际可访问图片地址。",
};

export type MessageKey = keyof typeof zh;

const en: Record<MessageKey, string> = {
  githubTooltip: "View charts-rs on GitHub",
  tabWorkbench: "Workbench",
  tabGallery: "Gallery",
  format: "Format",
  scale: "Scale",
  scaleTooltip: "Raster pixel scale (2× / 3× for HiDPI displays)",
  theme: "Theme",
  font: "Font",
  run: "Run",
  runTooltip: "Render the chart",
  copyLink: "Copy link",
  copyLinkTooltip: "Copy a shareable preview URL",
  mcpTooltip: "How to connect over MCP",
  switchLang: "中文",
  switchLangTooltip: "切换到中文",
  themeLightTooltip: "Switch to light mode",
  themeDarkTooltip: "Switch to dark mode",
  splitHorizontalTooltip: "Side-by-side split",
  splitVerticalTooltip: "Top-bottom split",
  examplesDrawerTooltip: "Toggle examples list",

  gallery: "Gallery",
  galleryHeading: "Chart & diagram DSL gallery",
  galleryLead:
    "Select any card to load it into the workbench for editing and export",
  backToWorkbench: "Back to workbench",
  categoryAll: "All",
  searchPlaceholder: "Search charts, types, uses…",
  galleryEmpty: "No chart matches. Try another keyword.",
  loadingExamples: "Loading gallery examples…",
  loadExamplesFailed: "Failed to load examples",

  categoryFeatured: "Featured",

  preview: "Preview",
  renderTimeTitle: "Time of the last render",
  outputSizeTitle: "Size of the response",
  rendering: "Rendering",
  ready: "Ready",
  jsonError: "JSON error",
  fit: "Fit",
  fitTooltip: "Fit to the stage",
  actualSizeTooltip: "Actual size (100%)",
  copy: "Copy",
  copySvgTooltip: "Copy the SVG source",
  copyImageTooltip: "Copy the image",
  download: "Download",
  downloadTooltip: "Download this chart",
  generating: "Rendering…",
  emptyTitle: "Pick an example to start",

  jsonOptions: "JSON options",
  mermaidSource: "Mermaid source",
  dotSource: "DOT source",
  editorModeMermaid: "Mermaid",
  editorModeDot: "DOT",
  editorModeJson: "JSON",
  mermaidModeTooltip: "Switch between raw Mermaid syntax and full JSON options",
  dotModeTooltip:
    "Switch between raw Graphviz DOT syntax and full JSON options",
  sourceModeTooltip: "Switch between raw diagram source and full JSON options",
  importSource: "Import source",
  importSourceTooltip:
    "Transpile SQL DDL, OpenAPI, Protobuf, GraphQL, etc. into a diagram",
  importSourceTitle: "Convert structured source to diagram",
  importSourceLead:
    "Deterministically transpile structured engineering inputs into Mermaid or Graphviz DOT source and preview it directly.",
  sourceFormatLabel: "Source format",
  loadSample: "Load sample",
  sourceInputPlaceholder:
    "Paste SQL DDL, OpenAPI JSON, JSON Schema, GraphQL SDL, Protobuf, Markdown outline, or dependency lockfile content…",
  convertAndPreview: "Convert & preview",
  convertSuccess: "Converted to",
  convertFailed: "Source conversion failed",
  sourceEmptyWarning: "Paste source content first",
  parseError: "Parse error",
  resizeEditor: "Drag to resize split pane",
  compactOn: "Compact",
  compactOff: "Plain",
  compactTooltip:
    "Compact SVG: no whitespace, merged paths. Same picture, fewer bytes.",
  simpleOn: "Simple",
  simpleOff: "Full",
  simpleTooltip: "Simple mode keeps only the common options",
  editorCollapse: "Collapse",
  editorExpand: "Show editor",

  invalidJson: "Invalid JSON",
  renderFailed: "Could not render the chart",
  linkCopied: "Preview URL copied",
  shortLinkCopied: "Short preview link copied",
  shortLinkExpired: "Short link not found or expired",
  copyFailed: "Copy failed",
  nothingToCopy: "No chart to copy yet",
  svgCopied: "SVG source copied",
  imageCopied: "Image copied",
  copyImageUnsupported:
    "This browser cannot copy images. Use download instead.",
  copyPdfUnsupported:
    "PDF cannot be copied to clipboard. Use download instead.",
  noSvgToDownload: "No SVG to download yet",
  noImageToDownload: "No image to download yet",

  mcpTitle: "Connect over MCP",
  mcpLead:
    "Let an LLM render 41 chart types (including 8 pure-Rust diagram DSLs and 26 Mermaid diagrams) and transpile 10 source formats over MCP (Streamable HTTP). Returns PNG, JPEG, WebP images, vector PDF, or SVG text.",
  mcpEndpoint: "Endpoint",
  mcpEndpointCopied: "Endpoint copied",
  mcpTools: "Tools",
  mcpToolList:
    "Lists all 41 chart types, 8 diagram languages, 10 source transpilers, variant guide, themes, loaded fonts, and registered maps.",
  mcpToolSchema:
    "Returns Draft 2020-12 JSON Schema (essential/full), diagram_capabilities, live enums, and verified examples (including all 26 Mermaid diagrams & C4).",
  mcpToolValidate:
    "Validates JSON options, RenderLimits, and diagram syntax, returning up to 50 structured issues and CJK/font warnings.",
  mcpToolRender:
    "Renders a chart from chart_type, options, format (png default; jpeg, webp, pdf, svg), and scale (1–4, default 2x raster / 1x pdf); defaults allow_links to false for all 8 DSLs.",
  mcpToolValidateDiagram:
    "Validates raw diagram source under an explicit language (`mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`) with line numbers and mismatch hints.",
  mcpToolRenderDiagram:
    "Renders diagram source directly across all 8 pure-Rust engines (raster scale defaults to 2x; allow_links defaults to false for safety).",
  mcpToolConvertSource:
    "Transpiles 10 structured engineering formats (`sql_ddl`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `markdown_outline`, `json`, `cargo_metadata`, `go_mod_graph`, `package_lock`) to Mermaid or DOT, optionally rendering in one call.",
  mcpResources: "Resources",
  mcpResourcesDesc:
    "Exposes charts://themes, charts://fonts, charts://maps, charts://diagrams, charts://sources, charts://mermaid/capabilities, charts://llms.txt, charts://llms-full.txt, charts://examples/{type}, and charts://examples/mermaid/{diagram}.",
  mcpCommandCopied: "Command copied",
  mcpConfig: "JSON config (.mcp.json)",
  mcpConfigCopied: "Config copied",
  mcpNote:
    "Clients that do not read MCP Resources still receive all runtime themes, fonts, maps, and examples inside tool responses. Pre-validation returns all issues in one pass so models can fix and retry.",
  workflow: "Workflow",
  workflowTooltip:
    "Configure Pro Key and export current chart as cURL, Dify/Coze OpenAPI, n8n, or Feishu/WeCom cards",
  workflowTitle: "Workflow Integration & Pro Key",
  workflowLead:
    "Generate copy-ready snippets from the active chart and format settings for scripts, Dify/Coze, n8n, or IM bots.",
  workflowProKeyLabel: "Pro Key (optional, saved in browser localStorage)",
  workflowProKeyPlaceholder:
    "Enter ck_pro_... to omit watermark, upsert fixed links, brand badges, and mint Signed URLs",
  workflowProKeyHint:
    "Attached via Authorization: Bearer <key> when creating/updating short links or Signed URLs from the workbench.",
  workflowProKeyMissing: "Enter a Pro Key before minting a Signed URL",
  workflowProKeyRequiredForFixed:
    "Enter a Pro Key to create or update a fixed short link",
  workflowFixedIdInvalid:
    "Fixed short-link ID must be 4-64 chars of A-Z, a-z, 0-9, '_', or '-'",
  workflowFixedIdLabel: "Fixed short-link ID (optional, Pro upsert)",
  workflowFixedIdPlaceholder: "e.g. daily-kpi (leave blank for random ID)",
  workflowWatermarkLabel: "Custom badge text (optional, max 64 chars)",
  workflowWatermarkPlaceholder: "e.g. Acme BI (blank = unwatermarked for Pro)",
  workflowMintShortLink: "Mint short link",
  workflowUpsertShortLink: "Upsert fixed link",
  workflowMintSignedUrl: "Mint Signed URL",
  workflowMintOk: "Minted live URL and updated templates below",
  workflowTabCurl: "cURL",
  workflowTabOpenApi: "Dify / Coze OpenAPI",
  workflowTabN8n: "n8n HTTP Request",
  workflowTabCards: "Feishu / WeCom Card",
  workflowOpenApiUrl: "OpenAPI 3.1 Schema URL",
  workflowOpenApiCopied: "OpenAPI URL copied",
  workflowOpenApiGuide:
    "Paste this URL into Dify Custom Tools or Coze OpenAPI Plugin import, then configure Bearer Auth (`Authorization: Bearer <Pro Key>`) for unwatermarked/white-label renders, fixed short-link upserts, Signed URLs, and 90d short links.",
  workflowCurlCopied: "cURL command copied",
  workflowN8nCopied: "n8n JSON copied",
  workflowFeishuCard: "Feishu / Lark Interactive Card JSON",
  workflowWecomCard: "WeCom Group Bot Card JSON",
  workflowCardCopied: "Card JSON copied",
  workflowUrlPreviewNote:
    "Snippets reflect your live editor payload. Click Mint short link or Mint Signed URL above to embed a live `/s/{id}` or `/api/charts?...&sig=...` URL.",
};

const messages: Record<Lang, Record<MessageKey, string>> = { zh, en };

export function translate(lang: Lang, key: MessageKey): string {
  return messages[lang][key];
}
