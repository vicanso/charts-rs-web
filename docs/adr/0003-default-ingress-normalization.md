# 渲染入口默认开启中日韩选字与确定性输入修复

`charts-rs-web` 在所有渲染、短链创建与报表生成入口（HTTP 与 MCP `render_*`）默认启用「入口归一化（Ingress Normalization）」：当请求未显式指定 `font_family` 且包含中日韩（CJK）字符时自动回退至服务端预置的默认中文字体，并默认开启底层 `charts-rs` 的确定性修复（`repair=true`，可通过参数显式关闭），同时通过响应头或 MCP 元数据透明回传实际应用的修复项；专门的预校验接口（如 MCP `validate_*`）则维持严格校验不改写输入。

## Considered Options

- **与 `charts-rs` 核心库一致默认关闭修复且回退 `Roboto`**：虽然与主库函数级默认契约完全一致，但在 Dify / Coze / n8n 等无多轮重试循环的自动化定时任务中，漏传 `font_family` 会直接导致 PNG/PDF 中文缺字或算错宽度，LLM 输出外层附带 Markdown 代码围栏或数字字符串也会直接触发 `400` 导致定时报表中断。

## Consequences

- `charts-rs` 核心库继续坚守「默认渲染路径永不自动改写输入」，而 `charts-rs-web` 作为面向工作流与 Agent 的应用网关默认承担无歧义归一化职责；两层职责刻意分离，后续维护者不得将网关默认行为回退为严格裸调。
- 所有自动修复仅限主库白名单内的零歧义机械修正，语义错误与子集外语法依旧明确报错并记录 `(code, feature)` 统计信号。
