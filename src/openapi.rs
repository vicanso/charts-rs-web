use serde_json::{Value, json};

/// Build a concise OpenAPI 3.1.0 specification tailored for 10-second import into
/// Dify, Coze, FastGPT, and GPT Actions, resolving `servers[0].url` dynamically.
pub fn build_openapi_spec(server_url: &str) -> Value {
    let resolved_url = if server_url.trim().is_empty() {
        "http://127.0.0.1:5000"
    } else {
        server_url.trim().trim_end_matches('/')
    };

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "charts-rs-web Workflow API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Pure-Rust chart, diagram, short-link, signed-URL, preset template, and multi-page Markdown report rendering API."
        },
        "servers": [
            {
                "url": resolved_url,
                "description": "Resolved charts-rs-web service endpoint"
            }
        ],
        "security": [
            { "BearerAuth": [] }
        ],
        "components": {
            "securitySchemes": {
                "BearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "bearerFormat": "Pro Key",
                    "description": "Optional Pro Key (`ck_pro_...`) to omit Free `vicanso` watermark badges, unlock 90d short links, create/update fixed short links (`PUT /api/charts/short-links/{id}`), customize white-label `watermark_text`/`footer_text`, and mint Signed URLs."
                }
            },
            "schemas": {
                "ChartRenderRequest": {
                    "type": "object",
                    "required": ["type"],
                    "properties": {
                        "type": {
                            "type": "string",
                            "description": "Chart or diagram type (`bar`, `line`, `pie`, `table`, `multi`, `mermaid`, `dot`, `d2`, `plantuml`, `c4`, `dbml`, `wavedrom`, `svgbob`, or a source format slug).",
                            "example": "bar"
                        },
                        "theme": {
                            "type": "string",
                            "description": "Theme name (`light`, `dark`, `ant`, `grafana`, `shadcn`, etc.)."
                        },
                        "font_family": {
                            "type": "string",
                            "description": "Loaded font family; auto-selects CJK font when CJK text is present and omitted."
                        },
                        "title_text": { "type": "string" },
                        "width": { "type": "number" },
                        "height": { "type": "number" },
                        "x_axis_data": {
                            "type": "array",
                            "items": { "type": ["string", "number"] }
                        },
                        "series_list": {
                            "type": "array",
                            "items": { "type": "object" }
                        },
                        "source": {
                            "type": "string",
                            "description": "Diagram or source format text when `type` is a diagram DSL or source transpiler."
                        },
                        "watermark_text": {
                            "type": "string",
                            "maxLength": 64,
                            "description": "Optional white-label corner badge text (max 64 single-line chars; requires Pro Key when server watermark is enabled)."
                        }
                    },
                    "additionalProperties": true
                },
                "ShortLinkResponse": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "path": { "type": "string" },
                        "url": { "type": "string", "format": "uri" },
                        "format": { "type": "string" },
                        "scale": { "type": "number" },
                        "ttl": { "type": ["integer", "null"] },
                        "expires_at": { "type": ["integer", "null"] },
                        "applied_fixes": { "type": "integer" },
                        "watermarked": { "type": "boolean" },
                        "watermark_text": { "type": ["string", "null"] },
                        "expose_meta": { "type": "boolean" },
                        "signed_read": { "type": "boolean" },
                        "revision": { "type": "integer" },
                        "is_fixed": { "type": "boolean" },
                        "updated": { "type": ["boolean", "null"] }
                    }
                },
                "SignedUrlResponse": {
                    "type": "object",
                    "properties": {
                        "url": { "type": "string", "format": "uri" },
                        "path": { "type": "string" },
                        "format": { "type": "string" },
                        "scale": { "type": "number" },
                        "expires_at": { "type": "integer" },
                        "watermark_text": { "type": ["string", "null"] }
                    }
                },
                "ReportRenderRequest": {
                    "type": "object",
                    "required": ["markdown"],
                    "properties": {
                        "markdown": {
                            "type": "string",
                            "description": "Constrained report Markdown containing headings (`#`/`##`/`###`), prose, GFM tables, alerts, `---` page breaks, and fenced chart/diagram blocks."
                        },
                        "title": { "type": "string" },
                        "theme": { "type": "string" },
                        "font_family": { "type": "string" },
                        "format": {
                            "type": "string",
                            "enum": ["pdf", "png", "svg", "webp", "jpeg", "avif"],
                            "default": "pdf"
                        },
                        "scale": { "type": "number", "minimum": 1, "maximum": 4 },
                        "quality": { "type": "integer", "minimum": 0, "maximum": 100 },
                        "repair": { "type": "boolean", "default": true },
                        "output": {
                            "type": "string",
                            "enum": ["binary", "short_link"],
                            "default": "binary"
                        },
                        "short_link_id": {
                            "type": "string",
                            "pattern": "^[A-Za-z0-9_-]{4,64}$",
                            "description": "Fixed short-link ID (Pro Key required) to idempotently create or update `/s/{id}` in place."
                        },
                        "ttl": { "type": "integer", "minimum": 1 },
                        "signed_read": { "type": "boolean" },
                        "expose_meta": { "type": "boolean" },
                        "watermark_text": {
                            "type": "string",
                            "maxLength": 64,
                            "description": "Optional white-label corner badge text (max 64 single-line chars; requires Pro Key when server watermark is enabled)."
                        },
                        "footer_text": {
                            "type": "string",
                            "maxLength": 64,
                            "description": "Optional white-label report footer text (max 64 single-line chars; requires Pro Key when server watermark is enabled)."
                        }
                    }
                },
                "TemplateRenderRequest": {
                    "type": "object",
                    "required": ["data"],
                    "properties": {
                        "preset": {
                            "type": "string",
                            "description": "Built-in or custom preset id (`weekly_kpi`, `daily_inspection`, `sql_insight`, `billing_statement`, `weekly_report`). Provide either `preset` or `template`."
                        },
                        "template": {
                            "description": "Inline Chart JSON template (with `{{path}}` / `{\"$var\": \"...\"}`) or Markdown report template (with `{{path}}`, `{{$json:path}}`, `{{#each ...}}`)."
                        },
                        "data": {
                            "type": "object",
                            "description": "JSON variable bindings object.",
                            "additionalProperties": true
                        },
                        "format": {
                            "type": "string",
                            "enum": ["png", "svg", "pdf", "webp", "jpeg", "avif"]
                        },
                        "scale": { "type": "number", "minimum": 1, "maximum": 4 },
                        "quality": { "type": "integer", "minimum": 0, "maximum": 100 },
                        "repair": { "type": "boolean", "default": true },
                        "output": {
                            "type": "string",
                            "enum": ["binary", "short_link"],
                            "default": "binary"
                        },
                        "short_link_id": {
                            "type": "string",
                            "pattern": "^[A-Za-z0-9_-]{4,64}$",
                            "description": "Fixed short-link ID (Pro Key required) to idempotently create or update `/s/{id}` in place."
                        },
                        "ttl": { "type": "integer", "minimum": 1 },
                        "signed_read": { "type": "boolean" },
                        "expose_meta": { "type": "boolean" },
                        "watermark_text": {
                            "type": "string",
                            "maxLength": 64
                        },
                        "footer_text": {
                            "type": "string",
                            "maxLength": 64
                        }
                    }
                },
                "PresetListResponse": {
                    "type": "object",
                    "properties": {
                        "presets": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "name": { "type": "string" },
                                    "description": { "type": "object" },
                                    "kind": { "type": "string", "enum": ["chart_json", "markdown"] },
                                    "variables": { "type": "array", "items": { "type": "object" } },
                                    "sample_data": { "type": "object" }
                                }
                            }
                        }
                    }
                }
            }
        },
        "paths": {
            "/api/charts/png": {
                "post": {
                    "operationId": "renderChart",
                    "summary": "Render chart or diagram to PNG",
                    "description": "Normalizes (deterministic repair + CJK font fallback) and renders JSON chart options or diagram DSL into a PNG image.",
                    "parameters": [
                        {
                            "name": "scale",
                            "in": "query",
                            "required": false,
                            "schema": { "type": "number", "minimum": 1, "maximum": 4, "default": 1 }
                        },
                        {
                            "name": "repair",
                            "in": "query",
                            "required": false,
                            "schema": { "type": "boolean", "default": true }
                        },
                        {
                            "name": "watermark_text",
                            "in": "query",
                            "required": false,
                            "schema": { "type": "string", "maxLength": 64 }
                        }
                    ],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/ChartRenderRequest" }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "Rendered PNG binary image",
                            "content": {
                                "image/png": {
                                    "schema": { "type": "string", "format": "binary" }
                                }
                            }
                        },
                        "400": { "description": "Validation or normalization error" }
                    }
                }
            },
            "/api/charts/short-links": {
                "post": {
                    "operationId": "createShortLink",
                    "summary": "Create a shareable chart short link",
                    "description": "Validates, normalizes, and stores chart options for a bounded TTL (24h Free cap, 30d default / 90d Pro cap) returning `/s/{id}` URL.",
                    "parameters": [
                        {
                            "name": "format",
                            "in": "query",
                            "schema": {
                                "type": "string",
                                "enum": ["svg", "png", "pdf", "webp", "jpeg", "avif"],
                                "default": "svg"
                            }
                        },
                        {
                            "name": "scale",
                            "in": "query",
                            "schema": { "type": "number", "minimum": 1, "maximum": 4 }
                        },
                        {
                            "name": "ttl",
                            "in": "query",
                            "schema": { "type": "integer", "minimum": 1 }
                        },
                        {
                            "name": "signed_read",
                            "in": "query",
                            "schema": { "type": "boolean", "default": false }
                        },
                        {
                            "name": "expose_meta",
                            "in": "query",
                            "schema": { "type": "boolean" }
                        },
                        {
                            "name": "repair",
                            "in": "query",
                            "schema": { "type": "boolean", "default": true }
                        },
                        {
                            "name": "watermark_text",
                            "in": "query",
                            "schema": { "type": "string", "maxLength": 64 }
                        },
                        {
                            "name": "short_link_id",
                            "in": "query",
                            "schema": { "type": "string", "pattern": "^[A-Za-z0-9_-]{4,64}$" }
                        }
                    ],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/ChartRenderRequest" }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "Created short link metadata and reachable URL",
                            "content": {
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/ShortLinkResponse" }
                                }
                            }
                        }
                    }
                }
            },
            "/api/charts/short-links/{id}": {
                "get": {
                    "operationId": "getShortLinkMeta",
                    "summary": "Retrieve stored short link metadata and chart options",
                    "parameters": [
                        {
                            "name": "id",
                            "in": "path",
                            "required": true,
                            "schema": { "type": "string", "pattern": "^[A-Za-z0-9_-]{1,64}$" }
                        }
                    ],
                    "responses": {
                        "200": { "description": "Stored short link metadata and options" },
                        "403": { "description": "Metadata is private to the owning Pro Key" },
                        "404": { "description": "Short link not found or expired" }
                    }
                },
                "put": {
                    "operationId": "upsertShortLink",
                    "summary": "Create or update a fixed short link in place (Pro Key required)",
                    "description": "Idempotently creates `/s/{id}` or updates an active short link owned by the same Pro Key, incrementing `revision`, refreshing TTL, busting ETag, and serving `Cache-Control: public, max-age=60, must-revalidate`.",
                    "security": [{ "BearerAuth": [] }],
                    "parameters": [
                        {
                            "name": "id",
                            "in": "path",
                            "required": true,
                            "schema": { "type": "string", "pattern": "^[A-Za-z0-9_-]{4,64}$" }
                        },
                        {
                            "name": "format",
                            "in": "query",
                            "schema": {
                                "type": "string",
                                "enum": ["svg", "png", "pdf", "webp", "jpeg", "avif"],
                                "default": "svg"
                            }
                        },
                        {
                            "name": "scale",
                            "in": "query",
                            "schema": { "type": "number", "minimum": 1, "maximum": 4 }
                        },
                        {
                            "name": "ttl",
                            "in": "query",
                            "schema": { "type": "integer", "minimum": 1 }
                        },
                        {
                            "name": "signed_read",
                            "in": "query",
                            "schema": { "type": "boolean", "default": false }
                        },
                        {
                            "name": "expose_meta",
                            "in": "query",
                            "schema": { "type": "boolean", "default": false }
                        },
                        {
                            "name": "repair",
                            "in": "query",
                            "schema": { "type": "boolean", "default": true }
                        },
                        {
                            "name": "watermark_text",
                            "in": "query",
                            "schema": { "type": "string", "maxLength": 64 }
                        }
                    ],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/ChartRenderRequest" }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "Created or updated fixed short link",
                            "content": {
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/ShortLinkResponse" }
                                }
                            }
                        },
                        "401": { "description": "Valid Pro Key required" },
                        "403": { "description": "Short link owned by another key or anonymous" }
                    }
                }
            },
            "/api/charts/signed-url": {
                "post": {
                    "operationId": "createSignedUrl",
                    "summary": "Mint a stateless HMAC Signed URL (Pro Key required)",
                    "description": "Normalizes chart options and signs a self-contained unwatermarked `/api/charts?...&pk=...&exp=...&sig=...` URL.",
                    "security": [{ "BearerAuth": [] }],
                    "parameters": [
                        {
                            "name": "format",
                            "in": "query",
                            "schema": {
                                "type": "string",
                                "enum": ["svg", "png", "pdf", "webp", "jpeg", "avif"],
                                "default": "svg"
                            }
                        },
                        {
                            "name": "scale",
                            "in": "query",
                            "schema": { "type": "number", "minimum": 1, "maximum": 4 }
                        },
                        {
                            "name": "ttl",
                            "in": "query",
                            "schema": { "type": "integer", "minimum": 1, "default": 86400 }
                        },
                        {
                            "name": "watermark_text",
                            "in": "query",
                            "schema": { "type": "string", "maxLength": 64 }
                        }
                    ],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/ChartRenderRequest" }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "Signed direct URL",
                            "content": {
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/SignedUrlResponse" }
                                }
                            }
                        },
                        "401": { "description": "Valid Pro Key required" }
                    }
                }
            },
            "/api/reports/render": {
                "post": {
                    "operationId": "renderMarkdownReport",
                    "summary": "Render multi-chart Markdown report to multi-page PDF, tall card, or short link",
                    "description": "Parses constrained report Markdown, renders embedded charts/diagrams/tables cleanly, and returns multi-page A4 vector PDF, continuous PNG/SVG, or a short link.",
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/ReportRenderRequest" }
                            },
                            "text/markdown": {
                                "schema": { "type": "string" }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "Rendered PDF/image binary or ShortLinkResponse JSON",
                            "content": {
                                "application/pdf": {
                                    "schema": { "type": "string", "format": "binary" }
                                },
                                "image/png": {
                                    "schema": { "type": "string", "format": "binary" }
                                },
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/ShortLinkResponse" }
                                }
                            }
                        }
                    }
                }
            },
            "/api/templates/render": {
                "post": {
                    "operationId": "renderTemplate",
                    "summary": "Bind variables into a preset or inline template and render",
                    "description": "Type-safely binds `data` into either a named `preset` or inline `template` (Chart JSON or Markdown), returning binary image/PDF or a short link.",
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/TemplateRenderRequest" }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "Rendered binary output or ShortLinkResponse JSON",
                            "content": {
                                "image/png": {
                                    "schema": { "type": "string", "format": "binary" }
                                },
                                "application/pdf": {
                                    "schema": { "type": "string", "format": "binary" }
                                },
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/ShortLinkResponse" }
                                }
                            }
                        }
                    }
                }
            },
            "/api/presets": {
                "get": {
                    "operationId": "listPresets",
                    "summary": "List available built-in and custom report presets",
                    "description": "Returns preset metadata, bilingual descriptions, variable schemas, and sample_data payloads.",
                    "responses": {
                        "200": {
                            "description": "Available report presets",
                            "content": {
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/PresetListResponse" }
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openapi_spec_contains_required_operations_and_security_scheme() {
        let spec = build_openapi_spec("https://charts.example.com");
        assert_eq!(spec["openapi"], "3.1.0");
        assert_eq!(spec["servers"][0]["url"], "https://charts.example.com");
        assert_eq!(
            spec["components"]["securitySchemes"]["BearerAuth"]["type"],
            "http"
        );
        assert_eq!(
            spec["components"]["securitySchemes"]["BearerAuth"]["scheme"],
            "bearer"
        );

        let paths = spec["paths"].as_object().unwrap();
        assert_eq!(
            paths["/api/charts/png"]["post"]["operationId"],
            "renderChart"
        );
        assert_eq!(
            paths["/api/charts/short-links"]["post"]["operationId"],
            "createShortLink"
        );
        assert_eq!(
            paths["/api/charts/short-links/{id}"]["get"]["operationId"],
            "getShortLinkMeta"
        );
        assert_eq!(
            paths["/api/charts/short-links/{id}"]["put"]["operationId"],
            "upsertShortLink"
        );
        assert_eq!(
            paths["/api/charts/signed-url"]["post"]["operationId"],
            "createSignedUrl"
        );
        assert_eq!(
            paths["/api/reports/render"]["post"]["operationId"],
            "renderMarkdownReport"
        );
        assert_eq!(
            paths["/api/templates/render"]["post"]["operationId"],
            "renderTemplate"
        );
        assert_eq!(paths["/api/presets"]["get"]["operationId"], "listPresets");

        let fallback = build_openapi_spec("");
        assert_eq!(fallback["servers"][0]["url"], "http://127.0.0.1:5000");
    }
}
