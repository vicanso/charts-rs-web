# 纯 Rust 受限 Markdown 报表子集与无状态模板绑定

多图报表能力采用「受限报表 Markdown 子集 + 纯 Rust 确定性排版」实现：核心排版与 `krilla` 多页矢量 PDF / 长图卡片导出下沉至 `charts-rs`（复用现有字体宽度测量、`Theme`、`TableChart` 与 `RenderLimits` 计数预算），`charts-rs-web` 负责 HTTP/MCP 协议适配、免费层 `vicanso` 角标叠加以及纯无状态的「报表预设（Report Preset）+ 内联模板（Inline Template）」结构化变量绑定，不在服务端数据库中持久化托管用户自定义模板。

## Considered Options

- **内嵌 `typst` 等通用排版引擎**：排版表达力最强，但会显著增大二进制体积与单次编译内存峰值，且难以纳入 `RenderLimits` 纯计数确定性预算，在低配单机高并发下存在 OOM 风险。
- **仅用 `MultiChart` 拼图而不排版 Markdown 文档**：实现最轻，但无法满足 LLM 直接输出一段图文分析 Markdown 即生成可归档/发邮件的多页矢量 PDF 报告的核心工作流诉求。
- **服务端数据库托管用户模板（`tpl_id`）**：虽能减小单次请求体积，但若跟随短链 90 天过期会导致企业定时任务突然失效，若永久保存则违背无账号/无重度持久化状态的极简架构边界。

## Consequences

- 明确拒绝任意 HTML/CSS 与复杂浮动排版，子集外语法按主库惯例明确报错而非静默忽略。
- 自定义模板随调用方自身的 Dify / Coze / n8n 工作流节点配置保存，每次请求无状态提交并完成类型安全的变量注入，规避低代码平台字符串拼接损坏 JSON 结构的问题。
