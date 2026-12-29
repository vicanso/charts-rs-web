import {
  Component,
  ReactNode,
  createRef,
  RefObject,
  MouseEvent as ReactMouseEvent,
  useEffect,
  useRef,
  useState,
} from "react";
import {
  ConfigProvider,
  theme,
  Select,
  Button,
  message,
  Switch,
  Spin,
  Tooltip,
  Input,
  Modal,
} from "antd";
import zhCN from "antd/locale/zh_CN";
import enUS from "antd/locale/en_US";
import type { editor } from "monaco-editor";
import axios, { AxiosError, AxiosRequestConfig } from "axios";

import { Lang, MessageKey, detectLang, translate } from "./i18n";

import "./App.css";

const { defaultAlgorithm, darkAlgorithm } = theme;

type UiTheme = "light" | "dark";
type SplitMode = "horizontal" | "vertical";

let monacoThemesReady = false;
function ensureMonacoThemes(edApi: typeof editor) {
  if (monacoThemesReady) {
    return;
  }
  monacoThemesReady = true;
  edApi.defineTheme("charts-light", {
    base: "vs",
    inherit: true,
    rules: [],
    colors: {
      "editor.background": "#ffffff",
      "editor.foreground": "#131416",
      "editor.lineHighlightBackground": "#f5f6f8",
      "editorLineNumber.foreground": "#9aa0a6",
      "editorLineNumber.activeForeground": "#131416",
      "editorGutter.background": "#ffffff",
      "editorIndentGuide.background1": "#eff1f3",
      "editorCursor.foreground": "#1b6c80",
    },
  });
  edApi.defineTheme("charts-dark", {
    base: "vs-dark",
    inherit: true,
    rules: [],
    colors: {
      "editor.background": "#161618",
      "editor.foreground": "#f4f4f5",
      "editor.lineHighlightBackground": "#1f1f23",
      "editorLineNumber.foreground": "#6e6e77",
      "editorLineNumber.activeForeground": "#f4f4f5",
      "editorGutter.background": "#161618",
      "editorIndentGuide.background1": "#27272a",
      "editorCursor.foreground": "#4eb8cf",
    },
  });
}

function monacoThemeFor(uiTheme: UiTheme): string {
  return uiTheme === "dark" ? "charts-dark" : "charts-light";
}

function defaultChartThemeFor(uiTheme: UiTheme): string {
  return uiTheme === "dark" ? "grafana" : "ant";
}

function applyUiThemeToDocument(uiTheme: UiTheme) {
  document.documentElement.dataset.theme = uiTheme;
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute("content", uiTheme === "dark" ? "#0e0e10" : "#f5f6f8");
  }
}

function createEditor(
  edApi: typeof editor,
  params: {
    dom: HTMLElement;
    uiTheme: UiTheme;
    value: string;
    language: "json" | "plaintext";
  },
): editor.IStandaloneCodeEditor {
  ensureMonacoThemes(edApi);
  const e = edApi.create(params.dom, {
    readOnly: false,
    value: params.value,
    language: params.language,
    theme: monacoThemeFor(params.uiTheme),
    automaticLayout: true,
    minimap: { enabled: false },
    scrollBeyondLastLine: false,
    padding: { top: 12, bottom: 12 },
    renderLineHighlight: "line",
    smoothScrolling: true,
    tabSize: 2,
    bracketPairColorization: { enabled: true },
  });
  e.updateOptions({
    fontSize: 13,
    lineNumbersMinChars: 3,
    wordWrap: "on",
    fontFamily:
      '"IBM Plex Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
    fontLigatures: true,
  });
  return e;
}

/** Crisp geometric product mark (no gradient square). */
function BrandMark() {
  return (
    <svg
      width="20"
      height="20"
      viewBox="0 0 20 20"
      fill="none"
      aria-hidden="true"
      className="brand-mark"
    >
      <rect
        x="3"
        y="10"
        width="3"
        height="6.5"
        rx="1"
        fill="currentColor"
        opacity="0.45"
      />
      <rect x="8.5" y="6" width="3" height="10.5" rx="1" fill="var(--accent)" />
      <rect x="14" y="3.5" width="3" height="13" rx="1" fill="currentColor" />
      <path
        d="M2 17.5h16"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
        opacity="0.55"
      />
    </svg>
  );
}

function ThemeIcon({ uiTheme }: { uiTheme: UiTheme }) {
  if (uiTheme === "dark") {
    return (
      <svg
        width="16"
        height="16"
        viewBox="0 0 16 16"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <circle cx="8" cy="8" r="3" />
        <path d="M8 1.75v1.5M8 12.75v1.5M2.93 2.93l1.06 1.06M12.01 12.01l1.06 1.06M1.75 8h1.5M12.75 8h1.5M2.93 13.07l1.06-1.06M12.01 3.99l1.06-1.06" />
      </svg>
    );
  }
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M13.5 9.8A5.5 5.5 0 0 1 6.2 2.5a5.5 5.5 0 1 0 7.3 7.3Z" />
    </svg>
  );
}

function SplitIcon({ splitMode }: { splitMode: SplitMode }) {
  if (splitMode === "horizontal") {
    return (
      <svg
        width="15"
        height="15"
        viewBox="0 0 16 16"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <rect x="2" y="2.5" width="12" height="11" rx="2" />
        <path d="M2 8.5h12" />
      </svg>
    );
  }
  return (
    <svg
      width="15"
      height="15"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.4"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="2" y="2.5" width="12" height="11" rx="2" />
      <path d="M7.5 2.5v11" />
    </svg>
  );
}

function SidebarToggleIcon() {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="2" y="2.5" width="12" height="11" rx="2" />
      <path d="M6.2 2.5v11" />
    </svg>
  );
}

function GithubLink({ lang }: { lang: Lang }) {
  return (
    <Tooltip title={translate(lang, "githubTooltip")}>
      <a
        href="https://github.com/vicanso/charts-rs"
        className="topbar-icon-link"
        target="_blank"
        rel="noreferrer"
        aria-label="GitHub repository"
      >
        <svg height="16" viewBox="0 0 16 16" width="16" aria-hidden="true">
          <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0 0 16 8c0-4.42-3.58-8-8-8z" />
        </svg>
      </a>
    </Tooltip>
  );
}

type GlyphKind =
  | "bar"
  | "stack"
  | "hbar"
  | "mix"
  | "waterfall"
  | "line"
  | "area"
  | "pie"
  | "radar"
  | "gauge"
  | "sunburst"
  | "scatter"
  | "heat"
  | "calendar"
  | "box"
  | "candle"
  | "funnel"
  | "treemap"
  | "sankey"
  | "tree"
  | "histogram"
  | "polar"
  | "chord"
  | "bubble"
  | "graph"
  | "parallel"
  | "river"
  | "step"
  | "halfpie"
  | "gantt"
  | "map"
  | "bullet"
  | "flows"
  | "mermaid"
  | "dot"
  | "c4"
  | "d2"
  | "dbml"
  | "plantuml"
  | "wavedrom"
  | "svgbob"
  | "stat"
  | "timeline"
  | "wordcloud"
  | "venn"
  | "table"
  | "multi"
  | "source";

type SourceChartType =
  | "mermaid"
  | "dot"
  | "dbml"
  | "wavedrom"
  | "svgbob"
  | "plantuml"
  | "c4"
  | "d2"
  | "sql_ddl"
  | "markdown_outline"
  | "json"
  | "open_api"
  | "json_schema"
  | "graphql_sdl"
  | "protobuf"
  | "cargo_metadata"
  | "go_mod_graph"
  | "package_lock";

const SOURCE_CHART_META: Record<
  SourceChartType,
  {
    badge: string;
    titleZh: string;
    titleEn: string;
    editorLang?: "json" | "plaintext";
  }
> = {
  mermaid: {
    badge: "Mermaid",
    titleZh: "Mermaid 源码",
    titleEn: "Mermaid source",
  },
  dot: { badge: "DOT", titleZh: "DOT 源码", titleEn: "DOT source" },
  c4: { badge: "C4", titleZh: "C4 / Structurizr 源码", titleEn: "C4 source" },
  d2: { badge: "D2", titleZh: "D2 源码", titleEn: "D2 source" },
  dbml: { badge: "DBML", titleZh: "DBML 源码", titleEn: "DBML source" },
  plantuml: {
    badge: "PlantUML",
    titleZh: "PlantUML 源码",
    titleEn: "PlantUML source",
  },
  wavedrom: {
    badge: "WaveDrom",
    titleZh: "WaveJSON 源码",
    titleEn: "WaveJSON source",
  },
  svgbob: {
    badge: "svgbob",
    titleZh: "svgbob ASCII 源码",
    titleEn: "svgbob source",
  },
  sql_ddl: {
    badge: "SQL DDL",
    titleZh: "SQL DDL 源码",
    titleEn: "SQL DDL source",
  },
  markdown_outline: {
    badge: "Markdown",
    titleZh: "Markdown 大纲",
    titleEn: "Markdown outline",
  },
  json: {
    badge: "JSON Tree",
    titleZh: "JSON 层级源码",
    titleEn: "JSON hierarchy source",
    editorLang: "json",
  },
  open_api: {
    badge: "OpenAPI",
    titleZh: "OpenAPI JSON",
    titleEn: "OpenAPI JSON",
    editorLang: "json",
  },
  json_schema: {
    badge: "JSON Schema",
    titleZh: "JSON Schema",
    titleEn: "JSON Schema",
    editorLang: "json",
  },
  graphql_sdl: {
    badge: "GraphQL",
    titleZh: "GraphQL SDL 源码",
    titleEn: "GraphQL SDL",
  },
  protobuf: {
    badge: "Protobuf",
    titleZh: "Protobuf 定义",
    titleEn: "Protobuf schema",
  },
  cargo_metadata: {
    badge: "Cargo",
    titleZh: "Cargo metadata JSON",
    titleEn: "Cargo metadata JSON",
    editorLang: "json",
  },
  go_mod_graph: {
    badge: "Go mod",
    titleZh: "go mod graph 源码",
    titleEn: "go mod graph",
  },
  package_lock: {
    badge: "npm lock",
    titleZh: "package-lock.json",
    titleEn: "package-lock.json",
    editorLang: "json",
  },
};

function asSourceChartType(chartType: unknown): SourceChartType | null {
  return typeof chartType === "string" && chartType in SOURCE_CHART_META
    ? (chartType as SourceChartType)
    : null;
}

function sourceEditorLang(
  sourceType: SourceChartType | null,
): "json" | "plaintext" {
  return (
    (sourceType && SOURCE_CHART_META[sourceType]?.editorLang) || "plaintext"
  );
}

type SourceFormatInfo = {
  format: string;
  slug: string;
  target_language: SourceChartType;
  description: string;
  minimal_example: string;
};

const DIAGRAM_CATEGORY_ALIASES = new Set([
  "dot",
  "c4",
  "d2",
  "dbml",
  "plantuml",
  "wavedrom",
  "svgbob",
]);

const SOURCE_CATEGORY_ALIASES = new Set([
  "sql_ddl",
  "markdown_outline",
  "json",
  "open_api",
  "json_schema",
  "graphql_sdl",
  "protobuf",
  "cargo_metadata",
  "go_mod_graph",
  "package_lock",
]);

function normalizeGalleryCategoryKey(
  raw: string,
  loadedCategoryKeys: string[],
  examplesLoaded: boolean,
): string {
  if (raw === "all" || raw === "featured") {
    return raw;
  }
  if (!examplesLoaded) {
    if (DIAGRAM_CATEGORY_ALIASES.has(raw)) {
      return "diagrams";
    }
    if (SOURCE_CATEGORY_ALIASES.has(raw)) {
      return "sources";
    }
    return raw;
  }
  if (loadedCategoryKeys.includes(raw)) {
    return raw;
  }
  if (
    DIAGRAM_CATEGORY_ALIASES.has(raw) &&
    loadedCategoryKeys.includes("diagrams")
  ) {
    return "diagrams";
  }
  if (
    SOURCE_CATEGORY_ALIASES.has(raw) &&
    loadedCategoryKeys.includes("sources")
  ) {
    return "sources";
  }
  return "all";
}

type ExampleItem = {
  id: string;
  chart_type: string;
  diagram_type?: string;
  label_zh: string;
  label_en: string;
  short: string;
  hint_zh: string;
  hint_en: string;
  glyph: GlyphKind;
  options: Record<string, unknown>;
  essential_keys: string[];
};

type ExampleCategory = {
  key: string;
  title_zh: string;
  title_en: string;
  items: ExampleItem[];
};

type ExamplesCatalogResponse = {
  featured: string[];
  categories: ExampleCategory[];
};

type DisplayCategory = {
  key: string;
  title: string;
  isFeatured?: boolean;
  items: ExampleItem[];
};

function itemText(item: ExampleItem, lang: Lang) {
  return {
    label: lang === "en" ? item.label_en : item.label_zh,
    hint: lang === "en" ? item.hint_en : item.hint_zh,
  };
}

/** Tiny monoline icons — readable at 16px, no dependency. */
function ChartGlyph({ kind, size = 16 }: { kind: GlyphKind; size?: number }) {
  const common = {
    width: size,
    height: size,
    viewBox: "0 0 18 18",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.5,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true as const,
  };
  switch (kind) {
    case "bar":
      return (
        <svg {...common}>
          <path d="M3 14V9M7 14V5M11 14V7M15 14V4" />
        </svg>
      );
    case "stack":
      return (
        <svg {...common}>
          <path d="M4 14V10H7V14H4ZM8.5 14V6H11.5V14H8.5ZM13 14V8H16V14H13Z" />
          <path d="M4 10V7H7V10M8.5 6V3.5H11.5V6" strokeOpacity="0.55" />
        </svg>
      );
    case "hbar":
      return (
        <svg {...common}>
          <path d="M3 4h10M3 9h13M3 14h7" />
        </svg>
      );
    case "mix":
      return (
        <svg {...common}>
          <path d="M4 14V9M8 14V6M12 14V10" />
          <path d="M3 11l4-3 4 2 4-5" />
        </svg>
      );
    case "waterfall":
      return (
        <svg {...common}>
          <path d="M3 13h3V8H3v5ZM8 8h3V5H8v3ZM13 11h3V7h-3v4Z" />
          <path d="M6 8h2M11 8h2" strokeOpacity="0.55" />
        </svg>
      );
    case "line":
      return (
        <svg {...common}>
          <path d="M2.5 12.5 6 8l3.5 3 5.5-7" />
        </svg>
      );
    case "area":
      return (
        <svg {...common}>
          <path d="M2.5 13.5 6 8l3.5 2.5L15 4.5" />
          <path
            d="M2.5 13.5 6 8l3.5 2.5L15 4.5V13.5H2.5Z"
            fill="currentColor"
            fillOpacity="0.15"
            stroke="none"
          />
        </svg>
      );
    case "pie":
      return (
        <svg {...common}>
          <circle cx="9" cy="9" r="6.2" />
          <path d="M9 2.8V9l5.2 3" />
        </svg>
      );
    case "radar":
      return (
        <svg {...common}>
          <path d="M9 2.5 14.5 6.2 12.4 13.5H5.6L3.5 6.2Z" />
          <path d="M9 6.2 11.6 8l-.9 2.8H7.3L6.4 8Z" strokeOpacity="0.55" />
        </svg>
      );
    case "gauge":
      return (
        <svg {...common}>
          <path d="M3.8 12a6 6 0 1 1 10.4 0" />
          <path d="M9 11.5 12 7" />
          <circle cx="9" cy="11.5" r="1" fill="currentColor" stroke="none" />
        </svg>
      );
    case "sunburst":
      return (
        <svg {...common}>
          <circle cx="9" cy="9" r="2.2" />
          <circle cx="9" cy="9" r="4.4" strokeOpacity="0.7" />
          <circle cx="9" cy="9" r="6.4" strokeOpacity="0.4" />
        </svg>
      );
    case "scatter":
      return (
        <svg {...common}>
          <circle cx="5" cy="12" r="1.2" fill="currentColor" stroke="none" />
          <circle cx="8" cy="7" r="1.2" fill="currentColor" stroke="none" />
          <circle cx="12" cy="10" r="1.2" fill="currentColor" stroke="none" />
          <circle cx="14" cy="5" r="1.2" fill="currentColor" stroke="none" />
        </svg>
      );
    case "heat":
      return (
        <svg {...common}>
          <path d="M3.5 3.5h3v3h-3zM7.5 3.5h3v3h-3zM11.5 3.5h3v3h-3zM3.5 7.5h3v3h-3zM7.5 7.5h3v3h-3zM11.5 7.5h3v3h-3zM3.5 11.5h3v3h-3zM7.5 11.5h3v3h-3zM11.5 11.5h3v3h-3z" />
        </svg>
      );
    case "calendar":
      return (
        <svg {...common}>
          <path d="M3.5 5h11v9.5h-11zM3.5 8h11M7 3.5v3M11 3.5v3" />
          <path d="M6 11h1.5M9 11h1.5M12 11h1" />
        </svg>
      );
    case "box":
      return (
        <svg {...common}>
          <path d="M6 4v2M12 4v2M6 12v2M12 12v2M5 6h8v6H5zM9 4v2M9 12v2" />
        </svg>
      );
    case "candle":
      return (
        <svg {...common}>
          <path d="M5 3v12M5 6h3v5H5zM11 3v12M10 5h3v6h-3z" />
        </svg>
      );
    case "funnel":
      return (
        <svg {...common}>
          <path d="M3 4h12l-3.5 4.5v4L9 15l-2.5-2.5v-4Z" />
        </svg>
      );
    case "treemap":
      return (
        <svg {...common}>
          <path d="M3 3h12v12H3zM9 3v12M3 9h6M9 7h6M12 7v8" />
        </svg>
      );
    case "sankey":
      return (
        <svg {...common}>
          <path d="M3 5h3c3 0 4 3 7 3h2M3 13h3c3 0 4-3 7-3h2" />
        </svg>
      );
    case "tree":
      return (
        <svg {...common}>
          <path d="M9 3v5M9 8H5v6M9 8h4v3M13 11v3" />
          <circle cx="9" cy="3" r="1.2" fill="currentColor" stroke="none" />
        </svg>
      );
    case "histogram":
      return (
        <svg {...common}>
          <path d="M3 14v-3h3V7h3V4h3v5h3v5M2 14h14" />
          <path d="M6 11v3M9 7v7M12 9v5" strokeOpacity="0.55" />
        </svg>
      );
    case "polar":
      return (
        <svg {...common}>
          <path d="M9 2.5A6.5 6.5 0 1 1 2.5 9" />
          <path d="M9 5.5A3.5 3.5 0 0 1 9 12.5" strokeOpacity="0.55" />
        </svg>
      );
    case "chord":
      return (
        <svg {...common}>
          <circle cx="9" cy="9" r="6.3" />
          <path
            d="M4.5 4.6Q9 9 13.5 4.6M3 10.8Q9 9 12.6 14.2"
            strokeOpacity="0.55"
          />
        </svg>
      );
    case "bubble":
      return (
        <svg {...common}>
          <circle cx="6" cy="11" r="3.2" />
          <circle cx="12.5" cy="6" r="2.2" />
          <circle cx="13" cy="12.5" r="1.3" />
        </svg>
      );
    case "graph":
      return (
        <svg {...common}>
          <path d="M5 5l7 2M5 5l2 8M12 7l-5 6M12 7l2 6" strokeOpacity="0.55" />
          <circle cx="5" cy="5" r="1.4" fill="currentColor" stroke="none" />
          <circle cx="12" cy="7" r="1.4" fill="currentColor" stroke="none" />
          <circle cx="7" cy="13" r="1.4" fill="currentColor" stroke="none" />
          <circle cx="14" cy="13" r="1.4" fill="currentColor" stroke="none" />
        </svg>
      );
    case "parallel":
      return (
        <svg {...common}>
          <path d="M3.5 3v12M9 3v12M14.5 3v12" />
          <path d="M3.5 6 9 11l5.5-5M3.5 12 9 6l5.5 6" strokeOpacity="0.55" />
        </svg>
      );
    case "river":
      return (
        <svg {...common}>
          <path d="M2.5 8C5 4 7 5 9 6.5S13 8 15.5 5M2.5 10C5 14 7 13 9 11.5S13 10 15.5 13" />
          <path d="M2.5 9h13" strokeOpacity="0.55" />
        </svg>
      );
    case "step":
      return (
        <svg {...common}>
          <path d="M2.5 13H6V9h3.5V6h3V4h3" />
        </svg>
      );
    case "halfpie":
      return (
        <svg {...common}>
          <path d="M3 12a6 6 0 0 1 12 0h-3a3 3 0 0 0-6 0Z" />
          <path d="M9 6v3" strokeOpacity="0.55" />
        </svg>
      );
    case "gantt":
      return (
        <svg {...common}>
          <path d="M3 4h6v2.5H3zM6 8h7v2.5H6zM10 12h5v2.5h-5z" />
        </svg>
      );
    case "map":
      return (
        <svg {...common}>
          <path d="M3 5l4-1.5 4 1.5 4-1.5v10l-4 1.5-4-1.5-4 1.5Z" />
          <path d="M7 3.5v10M11 5v10" strokeOpacity="0.55" />
        </svg>
      );
    case "bullet":
      return (
        <svg {...common}>
          <path d="M3 5.5h12M3 12.5h12" strokeOpacity="0.35" />
          <path d="M3 5.5h8M3 12.5h10" strokeWidth="2.5" />
          <path d="M13 3.5v4M11.5 10.5v4" />
        </svg>
      );
    case "flows":
      return (
        <svg {...common}>
          <path d="M3 13C5 6 10 4 15 5M3 13c4-1 7-3 9-7" />
          <path d="M13 3.5 15 5l-2 1.5" />
          <circle cx="3" cy="13" r="1.2" fill="currentColor" stroke="none" />
        </svg>
      );
    case "mermaid":
      return (
        <svg {...common}>
          <rect x="2.5" y="3" width="5" height="4" rx="1" />
          <rect x="10.5" y="11" width="5" height="4" rx="1" />
          <path d="M7.5 5h3a2 2 0 0 1 2 2v4M5 7v4a2 2 0 0 0 2 2h3.5" />
        </svg>
      );
    case "dot":
      return (
        <svg {...common}>
          <rect x="3" y="3" width="4.5" height="3.5" rx="1" />
          <circle cx="13.5" cy="5" r="2" />
          <rect x="6.5" y="11.5" width="5.5" height="3.5" rx="1" />
          <path d="M7.5 4.8h4M5.3 6.5L8 11.5M13 7l-2.5 4.5" />
        </svg>
      );
    case "c4":
      return (
        <svg {...common}>
          <rect x="2.5" y="3" width="5" height="4.5" rx="1" />
          <rect x="10.5" y="3" width="5" height="4.5" rx="1" />
          <rect x="6.5" y="10.5" width="5" height="4.5" rx="1" />
          <path d="M5 7.5v1.5h8V7.5M9 9v1.5" />
        </svg>
      );
    case "d2":
      return (
        <svg {...common}>
          <rect
            x="2.5"
            y="3"
            width="13"
            height="12"
            rx="1.8"
            strokeDasharray="2 1.5"
            strokeOpacity="0.6"
          />
          <rect x="4.5" y="5.5" width="4" height="3" rx="0.6" />
          <rect x="9.5" y="10" width="4" height="3" rx="0.6" />
          <path d="M6.5 8.5v2.8h3" />
        </svg>
      );
    case "dbml":
      return (
        <svg {...common}>
          <rect x="2.5" y="3.5" width="5.5" height="7" rx="0.8" />
          <path d="M2.5 6h5.5" />
          <rect x="10" y="7.5" width="5.5" height="7" rx="0.8" />
          <path d="M10 10h5.5M8 7h2v4" />
        </svg>
      );
    case "plantuml":
      return (
        <svg {...common}>
          <rect x="3" y="3" width="4" height="2.8" rx="0.6" />
          <rect x="11" y="3" width="4" height="2.8" rx="0.6" />
          <path d="M5 5.8v9.2M13 5.8v9.2" strokeOpacity="0.55" />
          <path d="M5.5 8.5h7M11 7l1.5 1.5L11 10M12.5 12.5h-7M7 11l-1.5 1.5L7 14" />
        </svg>
      );
    case "wavedrom":
      return (
        <svg {...common}>
          <path d="M2.5 12.5h2v-7h3v7h3v-7h3v7h2" />
        </svg>
      );
    case "svgbob":
      return (
        <svg {...common}>
          <path d="M3 4.5h5.5v4.5H3zM8.5 6.8h3v4.5M10 10l1.5 1.5L13 10M9 12.5h6" />
        </svg>
      );
    case "stat":
      return (
        <svg {...common}>
          <rect x="2.5" y="3.5" width="13" height="11" rx="1.8" />
          <path d="M5 7h4M5 11.5l2.5-2 2.2 1.4 3.3-2.9" />
        </svg>
      );
    case "timeline":
      return (
        <svg {...common}>
          <path d="M2.5 9h13" />
          <circle cx="5" cy="9" r="1.4" fill="currentColor" stroke="none" />
          <circle cx="9.5" cy="9" r="1.4" fill="currentColor" stroke="none" />
          <circle cx="13.5" cy="9" r="1.4" fill="currentColor" stroke="none" />
          <path d="M5 7.5V4.5M9.5 10.5v3M13.5 7.5V5" strokeOpacity="0.65" />
        </svg>
      );
    case "wordcloud":
      return (
        <svg {...common}>
          <path d="M3.5 8h11M5 5h6M4.5 11h8M7 14h4" />
        </svg>
      );
    case "venn":
      return (
        <svg {...common}>
          <circle cx="6.8" cy="10.2" r="4" />
          <circle cx="11.2" cy="10.2" r="4" />
          <circle cx="9" cy="6.6" r="4" strokeOpacity="0.65" />
        </svg>
      );
    case "table":
      return (
        <svg {...common}>
          <path d="M3.5 4h11v10h-11zM3.5 7.5h11M3.5 11h11M7.5 4v10M12 4v10" />
        </svg>
      );
    case "multi":
      return (
        <svg {...common}>
          <path d="M3 3h5.5v5.5H3zM9.5 3H15v5.5H9.5zM3 9.5h5.5V15H3zM9.5 9.5H15V15H9.5z" />
        </svg>
      );
    case "source":
      return (
        <svg {...common}>
          <path d="M6 5.5L2.8 9 6 12.5M12 5.5L15.2 9 12 12.5M10 4.5l-2 9" />
        </svg>
      );
    default:
      return (
        <svg {...common}>
          <path d="M3 14V9M7 14V5M11 14V7M15 14V4" />
        </svg>
      );
  }
}

const PREFS_KEY = "charts-rs-workbench-prefs-v2";
const PRO_KEY_STORAGE = "charts_rs_pro_key";

function loadProKey(): string {
  try {
    return localStorage.getItem(PRO_KEY_STORAGE) || "";
  } catch {
    return "";
  }
}

function saveProKey(val: string) {
  try {
    if (val) {
      localStorage.setItem(PRO_KEY_STORAGE, val);
    } else {
      localStorage.removeItem(PRO_KEY_STORAGE);
    }
  } catch {
    // ignore quota / private mode
  }
}

type WorkflowTab = "curl" | "openapi" | "n8n" | "cards";

type LabPrefs = {
  uiTheme?: UiTheme;
  chartThemeManual?: boolean;
  splitMode?: SplitMode;
  editorWidthPct?: number;
  simply?: boolean;
  compact?: boolean;
  editorHeight?: number;
  editorCollapsed?: boolean;
  format?: string;
  scale?: number;
  theme?: string;
  fontFamily?: string;
  currentChartType?: string;
  previewFit?: boolean;
  lang?: Lang;
  galleryCategory?: string;
};

function loadPrefs(): LabPrefs {
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (!raw) return {};
    return JSON.parse(raw) as LabPrefs;
  } catch {
    return {};
  }
}

function savePrefs(partial: LabPrefs) {
  try {
    const next = { ...loadPrefs(), ...partial };
    localStorage.setItem(PREFS_KEY, JSON.stringify(next));
  } catch {
    // ignore quota / private mode
  }
}

function isMac() {
  return /Mac|iPhone|iPad|iPod/i.test(
    navigator.platform || navigator.userAgent,
  );
}

const formatOptions = [
  { value: "svg", label: "Svg" },
  { value: "pdf", label: "Pdf" },
  { value: "png", label: "Png" },
  { value: "webp", label: "WebP" },
  { value: "avif", label: "Avif" },
  { value: "jpeg", label: "Jpeg" },
];

const scaleOptions = [
  { value: 1, label: "1x" },
  { value: 2, label: "2x" },
  { value: 3, label: "3x" },
];

function normalizeScale(raw: unknown): number {
  return raw === 1 || raw === 2 || raw === 3 ? raw : 2;
}

function parsePdfMediaBox(buf: ArrayBuffer): { width: number; height: number } {
  try {
    const text = new TextDecoder("latin1").decode(buf);
    const match = text.match(
      /\/MediaBox\s*\[\s*(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)\s*\]/,
    );
    if (match) {
      const w = Math.round(Number(match[3]) - Number(match[1]));
      const h = Math.round(Number(match[4]) - Number(match[2]));
      if (w > 0 && h > 0) {
        return { width: w, height: h };
      }
    }
  } catch {
    // ignore parse failure
  }
  return { width: 0, height: 0 };
}

function parseSvgSize(svg: string): { width: number; height: number } {
  const openTag = svg.match(/<svg\b[^>]*>/i)?.[0];
  if (!openTag) {
    return { width: 0, height: 0 };
  }
  const wMatch = openTag.match(/\bwidth=["']\s*([0-9.]+)(?:px)?\s*["']/i);
  const hMatch = openTag.match(/\bheight=["']\s*([0-9.]+)(?:px)?\s*["']/i);
  if (wMatch && hMatch) {
    const w = Math.round(Number(wMatch[1]));
    const h = Math.round(Number(hMatch[1]));
    if (w > 0 && h > 0) {
      return { width: w, height: h };
    }
  }
  const vbMatch = openTag.match(/\bviewBox=["']\s*([^"']+)\s*["']/i);
  if (vbMatch) {
    const parts = vbMatch[1]
      .trim()
      .split(/[\s,]+/)
      .map(Number);
    if (parts.length >= 4 && parts[2] > 0 && parts[3] > 0) {
      return { width: Math.round(parts[2]), height: Math.round(parts[3]) };
    }
  }
  return { width: 0, height: 0 };
}

// Full-mode base option defaults for standard charts (table, multi, mermaid and dot omit base axis/legend defaults).
const defaultOption: Record<string, unknown> = {
  width: 600,
  height: 400,
  margin: { left: 5, top: 5, right: 5, bottom: 5 },
  font_family: "Roboto",
  title_font_size: 18,
  title_font_weight: "bold",
  title_margin: { left: 0, top: 0, right: 0, bottom: 0 },
  title_align: "center",
  title_height: 30,
  sub_title_text: "Sub Title",
  sub_title_font_size: 14,
  sub_title_margin: { left: 0, top: 0, right: 0, bottom: 0 },
  sub_title_align: "center",
  sub_title_height: 20,
  legend_font_size: 14,
  legend_align: "center",
  legend_margin: { left: 0, top: 0, right: 0, bottom: 0 },
  legend_category: "normal",
  legend_show: true,
  x_axis_height: 30,
  x_axis_font_size: 14,
  x_axis_name_gap: 5,
  x_axis_name_rotate: 0,
  x_boundary_gap: true,
  x_axis_margin: { left: 0, top: 0, right: 0, bottom: 0 },
};

function isCommonBaseChart(chartType: string): boolean {
  return (
    chartType !== "table" &&
    chartType !== "multi" &&
    chartType !== "multi_chart" &&
    !asSourceChartType(chartType)
  );
}

interface AppState {
  uiTheme: UiTheme;
  chartThemeManual: boolean;
  splitMode: SplitMode;
  editorWidthPct: number;
  mobileNavOpen: boolean;
  lang: Lang;
  version: string;
  theme: string;
  format: string;
  scale: number;
  renderedScale: number;
  svg: string;
  imageData: string;
  fontFamilies: string[];
  themes: string[];
  fontFamily: string;
  width: number;
  height: number;
  pixelWidth: number;
  pixelHeight: number;
  editor: editor.IStandaloneCodeEditor | null;
  processing: boolean;
  simply: boolean;
  examplesLoaded: boolean;
  featuredIds: string[];
  categories: ExampleCategory[];
  examplesById: Record<string, ExampleItem>;
  currentChartType: string;
  editorMode: "json" | "source";
  sourceChartType: SourceChartType | null;
  sourceOptions: Record<string, unknown> | null;
  galleryQuery: string;
  galleryExpanded: boolean;
  galleryCategory: string;
  editorHeight: number;
  editorCollapsed: boolean;
  jsonError: string;
  renderMs: number | null;
  outputBytes: number | null;
  previewFit: boolean;
  compact: boolean;
  lastOkAt: number | null;
  mcpOpen: boolean;
  workflowOpen: boolean;
  workflowTab: WorkflowTab;
  proKey: string;
  workflowShortLinkId: string;
  workflowWatermarkText: string;
  workflowMintedUrl: string;
  workflowMinting: boolean;
  sourceFormats: SourceFormatInfo[];
  sourceModalOpen: boolean;
  sourceFormatSlug: string;
  sourceInputText: string;
  sourceConverting: boolean;
}

function loadChartFont() {
  if (typeof FontFace === "undefined") {
    return;
  }
  new FontFace("Roboto", "url(./api/fonts/default)").load().then(
    (face) => document.fonts.add(face),
    () => {
      // static preview fallback
    },
  );
}
loadChartFont();

const THUMB_CONCURRENCY = 4;
const thumbCache = new Map<string, Promise<string>>();
const themeThumbBundleCache = new Map<
  string,
  Promise<Record<string, string>>
>();
const thumbQueue: Array<() => void> = [];
let thumbRunning = 0;

function runThumbTask<T>(task: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const run = () => {
      thumbRunning++;
      task()
        .then(resolve, reject)
        .finally(() => {
          thumbRunning--;
          thumbQueue.shift()?.();
        });
    };
    if (thumbRunning < THUMB_CONCURRENCY) {
      run();
    } else {
      thumbQueue.push(run);
    }
  });
}

function loadThemeThumbBundle(
  themeName: string,
): Promise<Record<string, string>> {
  let pending = themeThumbBundleCache.get(themeName);
  if (!pending) {
    pending = axios
      .get<Record<string, string>>("./api/examples/thumbs", {
        params: { theme: themeName },
      })
      .then((res) => res.data);
    pending.catch(() => themeThumbBundleCache.delete(themeName));
    themeThumbBundleCache.set(themeName, pending);
  }
  return pending;
}

function loadThumb(item: ExampleItem, themeName: string): Promise<string> {
  const key = `${themeName}:${item.id}`;
  let pending = thumbCache.get(key);
  if (!pending) {
    pending = (async () => {
      try {
        const bundle = await loadThemeThumbBundle(themeName);
        if (typeof bundle?.[item.id] === "string") {
          return bundle[item.id];
        }
      } catch {
        // Fall back to individual render endpoint if batch request fails.
      }
      return runThumbTask(async () => {
        const options: Record<string, unknown> = {
          ...item.options,
          type: item.chart_type,
          theme: themeName,
          compact: true,
        };
        const { data } = await axios.post<string>("./api/charts/svg", options);
        return data;
      });
    })();
    pending.catch(() => thumbCache.delete(key));
    thumbCache.set(key, pending);
  }
  return pending;
}

const THUMB_STYLE =
  "<style>svg{display:block;width:100%;height:100%;pointer-events:none}</style>";

function ChartThumb({
  item,
  themeName,
}: {
  item: ExampleItem;
  themeName: string;
}) {
  const ref = useRef<HTMLSpanElement>(null);
  const hostRef = useRef<HTMLSpanElement>(null);
  const [ready, setReady] = useState(false);

  useEffect(() => {
    const el = ref.current;
    if (!el) {
      return;
    }
    let cancelled = false;
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) {
          return;
        }
        observer.disconnect();
        loadThumb(item, themeName).then(
          (svg) => {
            const host = hostRef.current;
            if (cancelled || !host) {
              return;
            }
            const root = host.shadowRoot || host.attachShadow({ mode: "open" });
            root.innerHTML = THUMB_STYLE + svg;
            root
              .querySelector("svg")
              ?.setAttribute("preserveAspectRatio", "xMidYMid meet");
            setReady(true);
          },
          () => {
            // keep glyph on error
          },
        );
      },
      { rootMargin: "240px" },
    );
    observer.observe(el);
    return () => {
      cancelled = true;
      observer.disconnect();
    };
  }, [item, themeName]);

  return (
    <span className={`gallery-thumb${ready ? " is-ready" : ""}`} ref={ref}>
      <span className="gallery-thumb-glyph">
        <ChartGlyph kind={item.glyph} size={22} />
      </span>
      <span className="gallery-thumb-svg" ref={hostRef} aria-hidden="true" />
    </span>
  );
}

function stringifyJson(value: unknown, indent = ""): string {
  const next = `${indent}  `;
  if (Array.isArray(value)) {
    if (value.every((item) => item === null || typeof item !== "object")) {
      const line = `[${value.map((item) => JSON.stringify(item) ?? "null").join(", ")}]`;
      if (indent.length + line.length <= 80) {
        return line;
      }
    }
    const items = value.map((item) => next + stringifyJson(item, next));
    return `[\n${items.join(",\n")}\n${indent}]`;
  }
  if (value !== null && typeof value === "object") {
    const items = Object.entries(value)
      .filter(([, item]) => item !== undefined)
      .map(
        ([key, item]) =>
          `${next}${JSON.stringify(key)}: ${stringifyJson(item, next)}`,
      );
    return items.length ? `{\n${items.join(",\n")}\n${indent}}` : "{}";
  }
  return JSON.stringify(value) ?? "null";
}

function formatJson(data: Record<string, unknown>) {
  const keys = Object.keys(data).sort();
  const result: Record<string, unknown> = {};
  keys.forEach((key) => {
    result[key] = data[key];
  });
  return stringifyJson(result);
}

function formatBytes(size: number) {
  if (size < 1024) {
    return `${size} B`;
  }
  const kb = size / 1024;
  return `${kb < 10 ? kb.toFixed(1) : Math.round(kb)} KB`;
}

const DEFAULT_EDITOR_HEIGHT = 280;
const MIN_EDITOR_HEIGHT = 140;
const MAX_EDITOR_HEIGHT_RATIO = 0.62;
const DEFAULT_EDITOR_WIDTH_PCT = 44;
const MIN_EDITOR_WIDTH_PCT = 25;
const MAX_EDITOR_WIDTH_PCT = 66;

type HashRoute =
  | { kind: "gallery"; category: string }
  | { kind: "chart"; id: string }
  | { kind: "mcp" }
  | { kind: "none" };

function decodeHashSegment(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

function parseHashRoute(rawHash: string): HashRoute {
  const trimmed = rawHash.trim().replace(/^#\/?/, "").replace(/\/+$/, "");
  if (!trimmed) {
    return { kind: "none" };
  }
  if (trimmed === "gallery") {
    return { kind: "gallery", category: "all" };
  }
  if (trimmed.startsWith("gallery/")) {
    const category = decodeHashSegment(trimmed.slice("gallery/".length));
    return { kind: "gallery", category: category || "all" };
  }
  if (trimmed === "mcp") {
    return { kind: "mcp" };
  }
  if (trimmed.startsWith("chart/")) {
    const id = decodeHashSegment(trimmed.slice("chart/".length));
    return id ? { kind: "chart", id } : { kind: "none" };
  }
  if (!trimmed.includes("/")) {
    const id = decodeHashSegment(trimmed);
    return id ? { kind: "chart", id } : { kind: "none" };
  }
  return { kind: "none" };
}

function formatHashRoute(route: HashRoute): string {
  switch (route.kind) {
    case "gallery":
      return route.category && route.category !== "all"
        ? `#gallery/${encodeURIComponent(route.category)}`
        : "#gallery";
    case "chart":
      return route.id ? `#chart/${encodeURIComponent(route.id)}` : "";
    case "mcp":
      return "#mcp";
    case "none":
      return "";
  }
}

class App extends Component<any, AppState> {
  editorInited: boolean;
  editorDom: RefObject<HTMLDivElement | null>;
  splitStageRef: RefObject<HTMLDivElement | null>;
  galleryScrollRef: RefObject<HTMLDivElement | null>;
  chartRequestId: number;
  debounceTimer: ReturnType<typeof setTimeout> | null;
  contentChangeDisposable: { dispose: () => void } | null;
  editorInstance: editor.IStandaloneCodeEditor | null;
  monacoEditorApi: typeof editor | null;
  pendingEditorText: string;
  pendingEditorLang: "json" | "plaintext";
  unmounted: boolean;
  resizingMode: SplitMode | null;
  resizeStartPos: number;
  resizeStartValue: number;
  ignoreContentChange: boolean;
  savedChartType: string;
  workflowEverOpened: boolean;

  constructor(props: any) {
    super(props);
    this.editorDom = createRef();
    this.splitStageRef = createRef();
    this.galleryScrollRef = createRef();
    this.editorInited = false;
    this.chartRequestId = 0;
    this.debounceTimer = null;
    this.contentChangeDisposable = null;
    this.editorInstance = null;
    this.monacoEditorApi = null;
    this.pendingEditorText = "";
    this.pendingEditorLang = "json";
    this.unmounted = false;
    this.resizingMode = null;
    this.resizeStartPos = 0;
    this.resizeStartValue = DEFAULT_EDITOR_HEIGHT;
    this.ignoreContentChange = false;
    this.workflowEverOpened = false;

    const prefs = loadPrefs();
    const uiTheme: UiTheme = prefs.uiTheme === "dark" ? "dark" : "light";
    applyUiThemeToDocument(uiTheme);

    const pairedDefault = defaultChartThemeFor(uiTheme);
    const chartTheme = prefs.theme || pairedDefault;
    const chartThemeManual =
      prefs.chartThemeManual ?? chartTheme !== pairedDefault;

    this.savedChartType = prefs.currentChartType || "";

    const hasShortParam = Boolean(
      new URLSearchParams(window.location.search).get("s")?.trim(),
    );
    const initialRoute = parseHashRoute(window.location.hash);
    const initialGalleryExpanded =
      !hasShortParam && initialRoute.kind === "gallery";
    const initialGalleryCategory =
      initialGalleryExpanded && initialRoute.kind === "gallery"
        ? normalizeGalleryCategoryKey(initialRoute.category, [], false)
        : normalizeGalleryCategoryKey(
            prefs.galleryCategory || "all",
            [],
            false,
          );
    const initialMcpOpen = !hasShortParam && initialRoute.kind === "mcp";

    this.state = {
      uiTheme,
      chartThemeManual,
      splitMode: prefs.splitMode === "vertical" ? "vertical" : "horizontal",
      editorWidthPct: prefs.editorWidthPct || DEFAULT_EDITOR_WIDTH_PCT,
      mobileNavOpen: false,
      lang:
        prefs.lang === "zh" || prefs.lang === "en" ? prefs.lang : detectLang(),
      version: "",
      theme: chartTheme,
      format: prefs.format || formatOptions[0].value,
      scale: normalizeScale(prefs.scale),
      renderedScale: normalizeScale(prefs.scale),
      fontFamilies: [],
      fontFamily: prefs.fontFamily || "",
      themes: [],
      editor: null,
      width: 0,
      height: 0,
      pixelWidth: 0,
      pixelHeight: 0,
      svg: "",
      imageData: "",
      processing: false,
      simply: prefs.simply ?? true,
      examplesLoaded: false,
      featuredIds: [],
      categories: [],
      examplesById: {},
      currentChartType: "",
      editorMode: "json",
      sourceChartType: null,
      sourceOptions: null,
      galleryQuery: "",
      galleryExpanded: initialGalleryExpanded,
      galleryCategory: initialGalleryCategory,
      editorHeight: prefs.editorHeight || DEFAULT_EDITOR_HEIGHT,
      editorCollapsed: prefs.editorCollapsed ?? false,
      jsonError: "",
      renderMs: null,
      outputBytes: null,
      previewFit: prefs.previewFit ?? true,
      compact: prefs.compact ?? true,
      lastOkAt: null,
      mcpOpen: initialMcpOpen,
      workflowOpen: false,
      workflowTab: "curl",
      proKey: loadProKey(),
      workflowShortLinkId: "",
      workflowWatermarkText: "",
      workflowMintedUrl: "",
      workflowMinting: false,
      sourceFormats: [],
      sourceModalOpen: false,
      sourceFormatSlug: "sql_ddl",
      sourceInputText: "",
      sourceConverting: false,
    };
  }

  async componentDidMount(): Promise<void> {
    window.addEventListener("keydown", this.handleGlobalKeydown);
    window.addEventListener("mousemove", this.handleResizeMove);
    window.addEventListener("mouseup", this.handleResizeEnd);
    window.addEventListener("hashchange", this.handleLocationChange);
    window.addEventListener("popstate", this.handleLocationChange);
    this.syncDocumentLang();

    if (!this.editorInited) {
      this.editorInited = true;
      void import("./monaco").then(({ editor: edApi }) => {
        if (this.unmounted || !this.editorDom.current) {
          return;
        }
        this.monacoEditorApi = edApi;
        const ed = createEditor(edApi, {
          dom: this.editorDom.current,
          uiTheme: this.state.uiTheme,
          value: this.pendingEditorText,
          language: this.pendingEditorLang,
        });
        this.editorInstance = ed;
        this.bindEditorChange();
        this.setState({ editor: ed });
      });
    } else {
      this.bindEditorChange();
    }

    const shortId = new URLSearchParams(window.location.search)
      .get("s")
      ?.trim();

    const [basicInfoResult, examplesResult, shortLinkResult] =
      await Promise.allSettled([
        axios.get<{
          families: string[];
          version: string;
          themes: string[];
          source_formats?: SourceFormatInfo[];
        }>("./api/basic-info"),
        axios.get<ExamplesCatalogResponse>("./api/examples"),
        shortId
          ? axios.get<{
              id: string;
              format: string;
              scale: number;
              options: Record<string, unknown>;
            }>(`./api/charts/short-links/${encodeURIComponent(shortId)}`)
          : Promise.resolve(null),
      ]);

    const nextState: Partial<AppState> = {};
    let loadedThemes = this.state.themes;
    if (basicInfoResult.status === "fulfilled") {
      const data = basicInfoResult.value.data;
      nextState.fontFamilies = data.families;
      nextState.version = data.version;
      nextState.themes = data.themes;
      loadedThemes = data.themes;
      if (data.themes.length > 0 && !data.themes.includes(this.state.theme)) {
        const fallbackTheme = data.themes.includes("light")
          ? "light"
          : data.themes[0];
        nextState.theme = fallbackTheme;
      }
      if (
        Array.isArray(data.source_formats) &&
        data.source_formats.length > 0
      ) {
        nextState.sourceFormats = data.source_formats;
        nextState.sourceFormatSlug = data.source_formats[0].slug;
      }
    }

    const currentRoute = parseHashRoute(window.location.hash);

    let initialId = "";
    let loadedCategoryKeys: string[] = [];
    if (examplesResult.status === "fulfilled") {
      const data = examplesResult.value.data;
      loadedCategoryKeys = data.categories.map((cat) => cat.key);
      const byId: Record<string, ExampleItem> = {};
      for (const cat of data.categories) {
        for (const item of cat.items) {
          byId[item.id] = item;
        }
      }
      const hashChartId =
        !shortId && currentRoute.kind === "chart" && byId[currentRoute.id]
          ? currentRoute.id
          : "";
      const fallbackId =
        data.featured.find((id) => Boolean(byId[id])) ||
        data.categories[0]?.items[0]?.id ||
        "";
      initialId =
        hashChartId ||
        (this.savedChartType && byId[this.savedChartType]
          ? this.savedChartType
          : fallbackId);
      nextState.examplesLoaded = true;
      nextState.featuredIds = data.featured;
      nextState.categories = data.categories;
      nextState.examplesById = byId;
      nextState.currentChartType = initialId;
    } else {
      nextState.examplesLoaded = true;
      message.error(this.t("loadExamplesFailed"));
    }

    const loadedShortLink =
      shortId &&
      shortLinkResult.status === "fulfilled" &&
      shortLinkResult.value?.data
        ? shortLinkResult.value.data
        : null;

    if (shortId && !loadedShortLink) {
      message.warning(this.t("shortLinkExpired"));
    }

    if (loadedShortLink) {
      const opts = loadedShortLink.options || {};
      const validFormat = formatOptions.some(
        (opt) => opt.value === loadedShortLink.format,
      )
        ? loadedShortLink.format
        : this.state.format;
      const nextScale = normalizeScale(Math.round(loadedShortLink.scale));
      nextState.format = validFormat;
      nextState.scale = nextScale;
      nextState.renderedScale = nextScale;
      if (typeof opts.compact === "boolean") {
        nextState.compact = opts.compact;
      }
      if (
        typeof opts.theme === "string" &&
        (loadedThemes.length === 0 || loadedThemes.includes(opts.theme))
      ) {
        nextState.theme = opts.theme;
        nextState.chartThemeManual =
          opts.theme !== defaultChartThemeFor(this.state.uiTheme);
      }
      if (typeof opts.font_family === "string" && opts.font_family.trim()) {
        nextState.fontFamily = opts.font_family;
      }
      nextState.currentChartType = "";
      nextState.galleryExpanded = false;
      nextState.mcpOpen = false;
      nextState.jsonError = "";
      const loadedSourceType = asSourceChartType(opts.type);
      if (loadedSourceType) {
        nextState.editorMode = "source";
        nextState.sourceChartType = loadedSourceType;
        nextState.sourceOptions = opts;
      } else {
        nextState.editorMode = "json";
        nextState.sourceChartType = null;
        nextState.sourceOptions = null;
      }
    } else if (currentRoute.kind === "gallery") {
      const validCat = normalizeGalleryCategoryKey(
        currentRoute.category,
        loadedCategoryKeys,
        true,
      );
      nextState.galleryExpanded = true;
      nextState.galleryCategory = validCat;
      nextState.mcpOpen = false;
    } else if (currentRoute.kind === "mcp") {
      nextState.mcpOpen = true;
      nextState.galleryExpanded = false;
    } else {
      nextState.galleryExpanded = false;
      nextState.mcpOpen = false;
    }

    this.setState(nextState as AppState, () => {
      if (loadedShortLink) {
        const opts = loadedShortLink.options || {};
        const loadedSourceType = asSourceChartType(opts.type);
        if (loadedSourceType) {
          const source =
            typeof opts.source === "string"
              ? opts.source
              : typeof opts.input === "string"
                ? opts.input
                : opts.source != null
                  ? JSON.stringify(opts.source, null, 2)
                  : opts.input != null
                    ? JSON.stringify(opts.input, null, 2)
                    : "";
          this.setEditorValue(source, sourceEditorLang(loadedSourceType));
        } else {
          this.setEditorValue(formatJson(opts), "json");
        }
        void this.generateChart({ silentJsonError: true });
        return;
      }
      if (initialId) {
        this.changeChartOption(initialId);
        const initialHash = this.state.mcpOpen
          ? "#mcp"
          : this.state.galleryExpanded
            ? formatHashRoute({
                kind: "gallery",
                category: this.state.galleryCategory,
              })
            : formatHashRoute({ kind: "chart", id: initialId });
        this.syncUrlHash(initialHash, {
          replace: true,
          clearShortParam: Boolean(shortId),
        });
        if (!this.state.galleryExpanded) {
          requestAnimationFrame(() => this.scrollActiveIntoView());
        }
      } else if (this.state.mcpOpen || this.state.galleryExpanded) {
        const initialHash = this.state.mcpOpen
          ? "#mcp"
          : formatHashRoute({
              kind: "gallery",
              category: this.state.galleryCategory,
            });
        this.syncUrlHash(initialHash, {
          replace: true,
          clearShortParam: Boolean(shortId),
        });
      }
    });
  }

  componentDidUpdate(_prev: Readonly<any>, prevState: Readonly<AppState>) {
    if (
      prevState.currentChartType !== this.state.currentChartType ||
      prevState.galleryExpanded !== this.state.galleryExpanded
    ) {
      this.scrollActiveIntoView();
    }
    if (prevState.galleryExpanded && !this.state.galleryExpanded) {
      requestAnimationFrame(() => this.state.editor?.layout());
    }
    if (prevState.splitMode !== this.state.splitMode) {
      requestAnimationFrame(() => this.state.editor?.layout());
    }
    if (prevState.lang !== this.state.lang) {
      this.syncDocumentLang();
    }
  }

  componentWillUnmount(): void {
    this.unmounted = true;
    if (this.debounceTimer) {
      clearTimeout(this.debounceTimer);
    }
    this.contentChangeDisposable?.dispose();
    window.removeEventListener("keydown", this.handleGlobalKeydown);
    window.removeEventListener("mousemove", this.handleResizeMove);
    window.removeEventListener("mouseup", this.handleResizeEnd);
    window.removeEventListener("hashchange", this.handleLocationChange);
    window.removeEventListener("popstate", this.handleLocationChange);
    this.revokeImageBlobUrl(this.state.imageData);
    this.state.editor?.dispose();
  }

  revokeImageBlobUrl(url?: string) {
    if (url && url.startsWith("blob:")) {
      URL.revokeObjectURL(url);
    }
  }

  t = (key: MessageKey) => translate(this.state.lang, key);

  syncDocumentLang() {
    document.documentElement.lang = this.state.lang === "zh" ? "zh-CN" : "en";
  }

  setLang(lang: Lang) {
    this.setState({ lang });
    this.persistPrefs({ lang });
  }

  toggleUiTheme = () => {
    const nextUiTheme: UiTheme =
      this.state.uiTheme === "light" ? "dark" : "light";
    applyUiThemeToDocument(nextUiTheme);
    this.monacoEditorApi?.setTheme(monacoThemeFor(nextUiTheme));

    const prevDefault = defaultChartThemeFor(this.state.uiTheme);
    const nextDefault = defaultChartThemeFor(nextUiTheme);
    const shouldPairChartTheme =
      !this.state.chartThemeManual || this.state.theme === prevDefault;
    const validTarget =
      this.state.themes.length === 0 || this.state.themes.includes(nextDefault)
        ? nextDefault
        : this.state.theme;

    if (shouldPairChartTheme && validTarget !== this.state.theme) {
      this.setState(
        {
          uiTheme: nextUiTheme,
          theme: validTarget,
          chartThemeManual: false,
        },
        () => {
          this.persistPrefs({
            uiTheme: nextUiTheme,
            theme: validTarget,
            chartThemeManual: false,
          });
          this.refreshChartOption();
        },
      );
      return;
    }

    this.setState({ uiTheme: nextUiTheme }, () => {
      this.persistPrefs({ uiTheme: nextUiTheme });
    });
  };

  toggleSplitMode = () => {
    const next: SplitMode =
      this.state.splitMode === "horizontal" ? "vertical" : "horizontal";
    this.setState({ splitMode: next, editorCollapsed: false }, () => {
      this.persistPrefs({ splitMode: next, editorCollapsed: false });
      requestAnimationFrame(() => this.state.editor?.layout());
    });
  };

  setChartTheme(nextTheme: string) {
    const paired = defaultChartThemeFor(this.state.uiTheme);
    const manual = nextTheme !== paired;
    this.setState({ theme: nextTheme, chartThemeManual: manual }, () => {
      this.persistPrefs({ theme: nextTheme, chartThemeManual: manual });
      this.refreshChartOption();
    });
  }

  bindEditorChange() {
    this.contentChangeDisposable?.dispose();
    this.contentChangeDisposable =
      this.editorInstance?.onDidChangeModelContent(() => {
        if (this.ignoreContentChange) {
          return;
        }
        if (this.state.editorMode === "json") {
          this.syncCompactFromEditor();
        }
        this.scheduleAutoRun();
      }) ?? null;
  }

  persistPrefs(partial: LabPrefs) {
    savePrefs(partial);
  }

  scrollActiveIntoView() {
    const root = this.galleryScrollRef.current;
    if (!root) return;
    const items = Array.from(
      root.querySelectorAll<HTMLElement>(".nav-item.active"),
    );
    const view = root.getBoundingClientRect();
    const inView = items.some((item) => {
      const rect = item.getBoundingClientRect();
      return rect.top >= view.top && rect.bottom <= view.bottom;
    });
    if (!inView) {
      items[0]?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    }
  }

  handleGlobalKeydown = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      if (
        this.state.mcpOpen ||
        this.state.sourceModalOpen ||
        this.state.workflowOpen
      ) {
        return;
      }
      if (this.state.mobileNavOpen) {
        this.setState({ mobileNavOpen: false });
        return;
      }
      if (this.state.galleryExpanded) {
        this.openWorkbench();
        return;
      }
    }
    const mod = event.metaKey || event.ctrlKey;
    if (mod && event.key === "Enter") {
      event.preventDefault();
      void this.generateChart({ silentJsonError: false });
      return;
    }
    if (mod && event.key.toLowerCase() === "s") {
      event.preventDefault();
      void this.generateChart({ silentJsonError: false });
    }
  };

  scheduleAutoRun = () => {
    if (this.debounceTimer) {
      clearTimeout(this.debounceTimer);
    }
    this.debounceTimer = setTimeout(() => {
      void this.generateChart({ silentJsonError: true });
    }, 480);
  };

  handleResizeStart = (event: ReactMouseEvent) => {
    event.preventDefault();
    const mode = this.state.splitMode;
    this.resizingMode = mode;
    if (mode === "horizontal") {
      this.resizeStartPos = event.clientX;
      this.resizeStartValue = this.state.editorWidthPct;
      document.body.style.cursor = "ew-resize";
    } else {
      this.resizeStartPos = event.clientY;
      this.resizeStartValue = this.state.editorHeight;
      document.body.style.cursor = "ns-resize";
    }
    document.body.style.userSelect = "none";
  };

  handleResizeMove = (event: MouseEvent) => {
    if (!this.resizingMode) {
      return;
    }
    if (this.resizingMode === "horizontal") {
      const stageEl = this.splitStageRef.current;
      const totalWidth =
        stageEl?.getBoundingClientRect().width || window.innerWidth;
      if (totalWidth <= 0) return;
      const deltaPct =
        ((event.clientX - this.resizeStartPos) / totalWidth) * 100;
      const next = Math.min(
        MAX_EDITOR_WIDTH_PCT,
        Math.max(
          MIN_EDITOR_WIDTH_PCT,
          Math.round((this.resizeStartValue + deltaPct) * 10) / 10,
        ),
      );
      this.setState({ editorWidthPct: next, editorCollapsed: false }, () => {
        this.state.editor?.layout();
        this.persistPrefs({ editorWidthPct: next, editorCollapsed: false });
      });
      return;
    }

    const delta = this.resizeStartPos - event.clientY;
    const maxHeight = Math.floor(window.innerHeight * MAX_EDITOR_HEIGHT_RATIO);
    const next = Math.min(
      maxHeight,
      Math.max(MIN_EDITOR_HEIGHT, this.resizeStartValue + delta),
    );
    this.setState({ editorHeight: next, editorCollapsed: false }, () => {
      this.state.editor?.layout();
      this.persistPrefs({ editorHeight: next, editorCollapsed: false });
    });
  };

  handleResizeEnd = () => {
    if (!this.resizingMode) {
      return;
    }
    this.resizingMode = null;
    document.body.style.cursor = "";
    document.body.style.userSelect = "";
  };

  setEditorValue(text: string, language: "json" | "plaintext") {
    this.pendingEditorText = text;
    this.pendingEditorLang = language;
    const ed = this.editorInstance || this.state.editor;
    if (!ed) return;
    this.ignoreContentChange = true;
    const model = ed.getModel();
    if (model && model.getLanguageId() !== language && this.monacoEditorApi) {
      this.monacoEditorApi.setModelLanguage(model, language);
    }
    ed.setValue(text);
    requestAnimationFrame(() => {
      this.ignoreContentChange = false;
    });
  }

  peekChartOption(): Record<string, unknown> | null {
    const ed = this.editorInstance || this.state.editor;
    const rawText = ed ? (ed.getValue() as string) : this.pendingEditorText;
    if (this.state.editorMode === "source" && this.state.sourceChartType) {
      const base = Object.assign({}, this.state.sourceOptions || {});
      base.type = this.state.sourceChartType;
      base.source = rawText;
      base.theme = this.state.theme;
      base.compact = this.state.compact;
      if (this.state.fontFamily) {
        base.font_family = this.state.fontFamily;
      }
      return base;
    }
    if (!rawText.trim()) {
      return null;
    }
    try {
      const parsed = JSON.parse(rawText) as unknown;
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        return parsed as Record<string, unknown>;
      }
      return null;
    } catch {
      return null;
    }
  }

  getChartOption(silent = false): Record<string, unknown> | null {
    const ed = this.editorInstance || this.state.editor;
    const rawText = ed ? (ed.getValue() as string) : this.pendingEditorText;
    if (this.state.editorMode === "source" && this.state.sourceChartType) {
      if (this.state.jsonError) {
        this.setState({ jsonError: "" });
      }
      return this.peekChartOption();
    }
    if (!rawText.trim() && (!ed || !this.state.examplesLoaded)) {
      return null;
    }
    try {
      const parsed = JSON.parse(rawText) as unknown;
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        throw new Error(this.t("invalidJson"));
      }
      if (this.state.jsonError) {
        this.setState({ jsonError: "" });
      }
      return parsed as Record<string, unknown>;
    } catch (err: any) {
      const msg = (err?.message as string) || this.t("invalidJson");
      if (!silent) {
        message.error(msg);
      }
      if (this.state.jsonError !== msg) {
        this.setState({ jsonError: msg });
      }
      return null;
    }
  }

  buildOptionsForExample(item: ExampleItem): Record<string, unknown> {
    const base =
      !this.state.simply && isCommonBaseChart(item.chart_type)
        ? Object.assign({}, defaultOption, item.options)
        : Object.assign({}, item.options);
    base.type = item.chart_type;
    return base;
  }

  applyThemeFontCompact(
    options: Record<string, unknown>,
  ): Record<string, unknown> {
    const next = Object.assign({}, options);
    next.theme = this.state.theme;
    next.compact = this.state.compact;
    const { fontFamily } = this.state;
    if (fontFamily) {
      if (Array.isArray(next.child_charts)) {
        delete next.font_family;
        next.child_charts = next.child_charts.map(
          (child: Record<string, unknown>) => ({
            ...child,
            font_family: fontFamily,
          }),
        );
      } else {
        next.font_family = fontFamily;
      }
    }
    return next;
  }

  changeChartOption(exampleId: string, autoRun = true) {
    const item = this.state.examplesById[exampleId];
    if (!item) {
      return;
    }
    this.persistPrefs({ currentChartType: exampleId });
    const raw = this.applyThemeFontCompact(this.buildOptionsForExample(item));

    const sourceType = asSourceChartType(item.chart_type);
    if (sourceType) {
      const source = typeof raw.source === "string" ? raw.source : "";
      this.setState(
        {
          editorMode: "source",
          sourceChartType: sourceType,
          sourceOptions: raw,
          jsonError: "",
        },
        () => {
          this.setEditorValue(source, sourceEditorLang(sourceType));
          if (autoRun) {
            void this.generateChart({ silentJsonError: true });
          }
        },
      );
      return;
    }

    this.setState(
      {
        editorMode: "json",
        sourceChartType: null,
        sourceOptions: null,
        jsonError: "",
      },
      () => {
        this.setEditorValue(formatJson(raw), "json");
        if (autoRun) {
          void this.generateChart({ silentJsonError: true });
        }
      },
    );
  }

  switchEditorMode(target: "source" | "json") {
    if (target === this.state.editorMode) {
      return;
    }

    if (target === "json") {
      const full = this.getChartOption(false);
      if (!full) return;
      const nextSourceType =
        asSourceChartType(full.type) || this.state.sourceChartType;
      this.setState(
        {
          editorMode: "json",
          sourceChartType: nextSourceType,
          sourceOptions: full,
        },
        () => {
          this.setEditorValue(formatJson(full), "json");
        },
      );
      return;
    }

    const parsed = this.getChartOption(false);
    if (!parsed) {
      return;
    }
    const nextSourceType =
      asSourceChartType(parsed.type) || this.state.sourceChartType;
    if (!nextSourceType) {
      return;
    }
    const source = typeof parsed.source === "string" ? parsed.source : "";
    this.setState(
      {
        editorMode: "source",
        sourceChartType: nextSourceType,
        sourceOptions: parsed,
        jsonError: "",
      },
      () => {
        this.setEditorValue(source, sourceEditorLang(nextSourceType));
      },
    );
  }

  syncCompactFromEditor() {
    const ed = this.editorInstance || this.state.editor;
    const { compact } = this.state;
    if (!ed) {
      return;
    }
    try {
      const parsed = JSON.parse(ed.getValue()) as { compact?: unknown };
      if (typeof parsed.compact !== "boolean" || parsed.compact === compact) {
        return;
      }
      this.setState({ compact: parsed.compact });
      this.persistPrefs({ compact: parsed.compact });
    } catch {
      // ignore while typing
    }
  }

  setCompact(compact: boolean) {
    const current = this.getChartOption(false);
    if (!current) {
      return;
    }
    this.setState({ compact }, () => {
      this.persistPrefs({ compact });
      current.compact = compact;
      this.updateChartOption(current);
      void this.generateChart({ silentJsonError: true });
    });
  }

  updateChartOption(options: Record<string, unknown>) {
    if (!options) {
      return;
    }
    const updated = this.applyThemeFontCompact(options);
    if (this.state.editorMode === "source") {
      this.setState({ sourceOptions: updated });
      return;
    }
    this.setEditorValue(formatJson(updated), "json");
  }

  refreshChartOption(autoRun = true) {
    const current = this.getChartOption(true);
    if (!current) {
      return;
    }
    this.updateChartOption(current);
    if (autoRun) {
      void this.generateChart({ silentJsonError: true });
    }
  }

  async generateAndCopy() {
    const value = this.getChartOption(false);
    if (!value) {
      return;
    }
    const { format, scale, proKey } = this.state;
    const scaleParam =
      format !== "svg" && format !== "pdf" ? `&scale=${scale}` : "";
    const trimmedKey = proKey.trim();
    let shortId = "";
    try {
      const { data } = await axios.post<{ id: string }>(
        `./api/charts/short-links?format=${format}${scaleParam}`,
        value,
        trimmedKey
          ? { headers: { Authorization: `Bearer ${trimmedKey}` } }
          : undefined,
      );
      shortId = data.id;
    } catch {
      // Fall back to the full URL if short-link storage is unavailable.
    }

    try {
      const url = shortId
        ? new URL(`s/${shortId}`, window.location.href).href
        : `${window.location.origin}${window.location.pathname}api/charts?format=${format}${scaleParam}&opts=${encodeURIComponent(JSON.stringify(value))}`;
      await navigator.clipboard.writeText(url);
      message.success(this.t(shortId ? "shortLinkCopied" : "linkCopied"));
    } catch (err: any) {
      message.error(err?.message || String(err), 10);
    }
  }

  async copyText(text: string, okMessage: string) {
    try {
      await navigator.clipboard.writeText(text);
      message.success(okMessage);
    } catch (err: any) {
      message.error(err?.message || this.t("copyFailed"), 8);
    }
  }

  renderMcpCode(text: string, okMessage: string) {
    return (
      <div className="mcp-code">
        <pre>{text}</pre>
        <Button
          size="small"
          type="text"
          onClick={() => this.copyText(text, okMessage)}
        >
          {this.t("copy")}
        </Button>
      </div>
    );
  }

  renderMcpGuide() {
    const url = new URL("mcp", window.location.href).href;
    const command = `claude mcp add --transport http charts ${url}`;
    const config = JSON.stringify(
      { mcpServers: { charts: { type: "http", url } } },
      null,
      2,
    );
    return (
      <Modal
        title={this.t("mcpTitle")}
        open={this.state.mcpOpen}
        footer={null}
        width={640}
        onCancel={this.closeMcpModal}
      >
        <p className="mcp-lead">{this.t("mcpLead")}</p>
        <section className="mcp-section">
          <div className="mcp-label">{this.t("mcpEndpoint")}</div>
          {this.renderMcpCode(url, this.t("mcpEndpointCopied"))}
        </section>
        <section className="mcp-section">
          <div className="mcp-label">{this.t("mcpTools")}</div>
          <ul className="mcp-tools">
            <li>
              <code>list_chart_types</code>
              {this.t("mcpToolList")}
            </li>
            <li>
              <code>get_chart_schema</code>
              {this.t("mcpToolSchema")}
            </li>
            <li>
              <code>validate_chart</code>
              {this.t("mcpToolValidate")}
            </li>
            <li>
              <code>render_chart</code>
              {this.t("mcpToolRender")}
            </li>
            <li>
              <code>validate_diagram</code>
              {this.t("mcpToolValidateDiagram")}
            </li>
            <li>
              <code>render_diagram</code>
              {this.t("mcpToolRenderDiagram")}
            </li>
            <li>
              <code>convert_source</code>
              {this.t("mcpToolConvertSource")}
            </li>
          </ul>
        </section>
        <section className="mcp-section">
          <div className="mcp-label">{this.t("mcpResources")}</div>
          <p className="mcp-lead">{this.t("mcpResourcesDesc")}</p>
        </section>
        <section className="mcp-section">
          <div className="mcp-label">Claude Code</div>
          {this.renderMcpCode(command, this.t("mcpCommandCopied"))}
        </section>
        <section className="mcp-section">
          <div className="mcp-label">{this.t("mcpConfig")}</div>
          {this.renderMcpCode(config, this.t("mcpConfigCopied"))}
        </section>
        <p className="mcp-note">{this.t("mcpNote")}</p>
      </Modal>
    );
  }

  openWorkflowModal = () => {
    this.setState({ workflowOpen: true });
  };

  closeWorkflowModal = () => {
    this.setState({ workflowOpen: false });
  };

  handleProKeyChange = (nextKey: string) => {
    saveProKey(nextKey);
    this.setState({ proKey: nextKey });
  };

  mintWorkflowUrl = async (kind: "short_link" | "signed_url") => {
    const value = this.getChartOption(false);
    if (!value) {
      return;
    }
    const {
      format,
      scale,
      proKey,
      workflowShortLinkId,
      workflowWatermarkText,
    } = this.state;
    const trimmedKey = proKey.trim();
    const fixedId = workflowShortLinkId.trim();
    const wmText = workflowWatermarkText.trim();
    if (kind === "signed_url" && !trimmedKey) {
      message.warning(this.t("workflowProKeyMissing"));
      return;
    }
    if (kind === "short_link" && fixedId) {
      if (!trimmedKey) {
        message.warning(this.t("workflowProKeyRequiredForFixed"));
        return;
      }
      if (!/^[A-Za-z0-9_-]{4,64}$/.test(fixedId)) {
        message.warning(this.t("workflowFixedIdInvalid"));
        return;
      }
    }
    const queryParts = [`format=${encodeURIComponent(format)}`];
    if (format !== "svg" && format !== "pdf") {
      queryParts.push(`scale=${encodeURIComponent(String(scale))}`);
    }
    if (wmText) {
      queryParts.push(`watermark_text=${encodeURIComponent(wmText)}`);
    }
    const qs = queryParts.join("&");
    const headers = trimmedKey
      ? { Authorization: `Bearer ${trimmedKey}` }
      : undefined;
    this.setState({ workflowMinting: true });
    try {
      const request =
        kind === "signed_url"
          ? axios.post<{ url?: string; path?: string }>(
              `./api/charts/signed-url?${qs}`,
              value,
              headers ? { headers } : undefined,
            )
          : fixedId
            ? axios.put<{ url?: string; path?: string }>(
                `./api/charts/short-links/${encodeURIComponent(fixedId)}?${qs}`,
                value,
                headers ? { headers } : undefined,
              )
            : axios.post<{ url?: string; path?: string }>(
                `./api/charts/short-links?${qs}`,
                value,
                headers ? { headers } : undefined,
              );
      const { data } = await request;
      const resolved =
        data.url && /^https?:\/\//i.test(data.url)
          ? data.url
          : data.path
            ? new URL(data.path.replace(/^\//, ""), window.location.href).href
            : "";
      this.setState({ workflowMintedUrl: resolved, workflowMinting: false });
      message.success(this.t("workflowMintOk"));
    } catch (err: any) {
      this.setState({ workflowMinting: false });
      const raw = err?.response?.data;
      const msg =
        (typeof raw === "object" && raw?.message) ||
        err?.message ||
        this.t("convertFailed");
      message.error(msg, 8);
    }
  };

  renderWorkflowModal() {
    const {
      workflowOpen,
      workflowTab,
      proKey,
      workflowShortLinkId,
      workflowWatermarkText,
      format,
      scale,
      workflowMintedUrl,
      workflowMinting,
    } = this.state;
    if (workflowOpen) {
      this.workflowEverOpened = true;
    }
    if (!this.workflowEverOpened) {
      return null;
    }
    const baseHref = window.location.href.split("#")[0].split("?")[0];
    const origin = new URL(".", baseHref).href.replace(/\/$/, "");
    const activePayload = this.peekChartOption() || {
      type: "bar",
      x_axis_data: ["Mon", "Tue", "Wed"],
      series_list: [{ name: "Visits", data: [120, 185, 240] }],
    };
    const payloadPretty = JSON.stringify(activePayload, null, 2);
    const payloadCompact = JSON.stringify(activePayload);
    const fixedId = workflowShortLinkId.trim();
    const wmText = workflowWatermarkText.trim();
    const directQueryParts: string[] = [];
    if (format !== "svg" && format !== "pdf") {
      directQueryParts.push(`scale=${scale}`);
    }
    if (wmText) {
      directQueryParts.push(`watermark_text=${encodeURIComponent(wmText)}`);
    }
    const scaleQuery = directQueryParts.length
      ? `?${directQueryParts.join("&")}`
      : "";
    const slQueryParts = [`format=${format}`];
    if (format !== "svg" && format !== "pdf") {
      slQueryParts.push(`scale=${scale}`);
    }
    if (wmText) {
      slQueryParts.push(`watermark_text=${encodeURIComponent(wmText)}`);
    }
    const slQuery = slQueryParts.join("&");
    const shortLinkMethod = fixedId ? "PUT" : "POST";
    const shortLinkEndpoint = fixedId
      ? `${origin}/api/charts/short-links/${encodeURIComponent(fixedId)}?${slQuery}`
      : `${origin}/api/charts/short-links?${slQuery}`;
    const shortLinkCurlComment = fixedId
      ? `# Upsert fixed /s/${fixedId} short link`
      : "# Persistent /s/{id} short link";
    const trimmedKey = proKey.trim();
    const authHeaderLine = trimmedKey
      ? `  -H 'Authorization: Bearer ${trimmedKey}' \\\n`
      : "";
    const curlSnippet =
      `# Direct render (${format.toUpperCase()})\n` +
      `curl -sX POST '${origin}/api/charts/${format}${scaleQuery}' \\\n` +
      `  -H 'Content-Type: application/json' \\\n` +
      authHeaderLine +
      `  -d '${payloadCompact.replace(/'/g, "'\\''")}' -o chart.${format}\n\n` +
      `${shortLinkCurlComment}\n` +
      `curl -sX ${shortLinkMethod} '${shortLinkEndpoint}' \\\n` +
      `  -H 'Content-Type: application/json' \\\n` +
      authHeaderLine +
      `  -d '${payloadCompact.replace(/'/g, "'\\''")}'`;

    const openApiUrl = `${origin}/openapi.json`;
    const n8nSnippet = JSON.stringify(
      {
        name: "Render Chart via charts-rs-web",
        type: "n8n-nodes-base.httpRequest",
        typeVersion: 4.2,
        parameters: {
          method: shortLinkMethod,
          url: shortLinkEndpoint,
          sendHeaders: Boolean(trimmedKey),
          headerParameters: trimmedKey
            ? {
                parameters: [
                  {
                    name: "Authorization",
                    value: `Bearer ${trimmedKey}`,
                  },
                ],
              }
            : undefined,
          sendBody: true,
          specifyBody: "json",
          jsonBody: payloadPretty,
        },
      },
      null,
      2,
    );

    const cardFmt = format === "pdf" ? "png" : format;
    const cardScale =
      cardFmt !== "svg" && cardFmt !== "pdf" ? `&scale=${scale}` : "";
    const cardWm = wmText
      ? `&watermark_text=${encodeURIComponent(wmText)}`
      : "";
    const chartUrl =
      workflowMintedUrl ||
      `${origin}/api/charts?format=${cardFmt}${cardScale}${cardWm}&opts=${encodeURIComponent(payloadCompact)}`;
    const cardTitle =
      typeof activePayload.title_text === "string" &&
      activePayload.title_text.trim()
        ? activePayload.title_text.trim()
        : "Charts-rs Report";

    const feishuCardJson = JSON.stringify(
      {
        msg_type: "interactive",
        card: {
          header: {
            template: "blue",
            title: { tag: "plain_text", content: cardTitle },
          },
          elements: [
            {
              tag: "markdown",
              content: `![${cardTitle}](${chartUrl})`,
            },
            {
              tag: "action",
              actions: [
                {
                  tag: "button",
                  text: { tag: "plain_text", content: "Open Chart" },
                  type: "primary",
                  url: chartUrl,
                },
              ],
            },
          ],
        },
      },
      null,
      2,
    );

    const wecomCardJson = JSON.stringify(
      {
        msgtype: "news",
        news: {
          articles: [
            {
              title: cardTitle,
              description: `Rendered by charts-rs-web (${cardFmt.toUpperCase()})`,
              url: chartUrl,
              picurl: chartUrl,
            },
          ],
        },
      },
      null,
      2,
    );

    const tabs: Array<{ key: WorkflowTab; label: string }> = [
      { key: "curl", label: this.t("workflowTabCurl") },
      { key: "openapi", label: this.t("workflowTabOpenApi") },
      { key: "n8n", label: this.t("workflowTabN8n") },
      { key: "cards", label: this.t("workflowTabCards") },
    ];

    return (
      <Modal
        title={this.t("workflowTitle")}
        open={workflowOpen}
        onCancel={this.closeWorkflowModal}
        footer={null}
        width={680}
      >
        <p className="mcp-lead">{this.t("workflowLead")}</p>

        <section className="mcp-section">
          <div className="mcp-label">{this.t("workflowProKeyLabel")}</div>
          <div className="workflow-key-row">
            <Input.Password
              value={proKey}
              onChange={(e) => this.handleProKeyChange(e.target.value)}
              placeholder={this.t("workflowProKeyPlaceholder")}
              allowClear
            />
            <Button
              size="small"
              loading={workflowMinting}
              onClick={() => void this.mintWorkflowUrl("short_link")}
            >
              {fixedId
                ? this.t("workflowUpsertShortLink")
                : this.t("workflowMintShortLink")}
            </Button>
            <Button
              size="small"
              loading={workflowMinting}
              onClick={() => void this.mintWorkflowUrl("signed_url")}
            >
              {this.t("workflowMintSignedUrl")}
            </Button>
          </div>
          <div className="workflow-options-row">
            <div className="workflow-option-field">
              <div className="workflow-option-label">
                {this.t("workflowFixedIdLabel")}
              </div>
              <Input
                size="small"
                value={workflowShortLinkId}
                maxLength={64}
                onChange={(e) =>
                  this.setState({ workflowShortLinkId: e.target.value })
                }
                placeholder={this.t("workflowFixedIdPlaceholder")}
                allowClear
              />
            </div>
            <div className="workflow-option-field">
              <div className="workflow-option-label">
                {this.t("workflowWatermarkLabel")}
              </div>
              <Input
                size="small"
                value={workflowWatermarkText}
                maxLength={64}
                onChange={(e) =>
                  this.setState({ workflowWatermarkText: e.target.value })
                }
                placeholder={this.t("workflowWatermarkPlaceholder")}
                allowClear
              />
            </div>
          </div>
          <p className="workflow-hint">{this.t("workflowProKeyHint")}</p>
        </section>

        <div className="workflow-tabs" role="tablist">
          {tabs.map((tab) => (
            <button
              key={tab.key}
              type="button"
              role="tab"
              aria-selected={workflowTab === tab.key}
              className={`workflow-tab${workflowTab === tab.key ? " active" : ""}`}
              onClick={() => this.setState({ workflowTab: tab.key })}
            >
              {tab.label}
            </button>
          ))}
        </div>

        {workflowTab === "curl" && (
          <section className="mcp-section">
            {this.renderMcpCode(curlSnippet, this.t("workflowCurlCopied"))}
          </section>
        )}

        {workflowTab === "openapi" && (
          <>
            <section className="mcp-section">
              <div className="mcp-label">{this.t("workflowOpenApiUrl")}</div>
              {this.renderMcpCode(openApiUrl, this.t("workflowOpenApiCopied"))}
            </section>
            <p className="mcp-note">{this.t("workflowOpenApiGuide")}</p>
          </>
        )}

        {workflowTab === "n8n" && (
          <section className="mcp-section">
            {this.renderMcpCode(n8nSnippet, this.t("workflowN8nCopied"))}
          </section>
        )}

        {workflowTab === "cards" && (
          <>
            <section className="mcp-section">
              <div className="mcp-label">{this.t("workflowFeishuCard")}</div>
              {this.renderMcpCode(feishuCardJson, this.t("workflowCardCopied"))}
            </section>
            <section className="mcp-section">
              <div className="mcp-label">{this.t("workflowWecomCard")}</div>
              {this.renderMcpCode(wecomCardJson, this.t("workflowCardCopied"))}
            </section>
            <p className="mcp-note">{this.t("workflowUrlPreviewNote")}</p>
          </>
        )}
      </Modal>
    );
  }

  openSourceModal = () => {
    const { sourceFormats, sourceFormatSlug } = this.state;
    const validSlug =
      sourceFormats.find((f) => f.slug === sourceFormatSlug)?.slug ||
      sourceFormats[0]?.slug ||
      "sql_ddl";
    this.setState({
      sourceModalOpen: true,
      sourceFormatSlug: validSlug,
    });
  };

  closeSourceModal = () => {
    this.setState({ sourceModalOpen: false });
  };

  loadSourceSample = () => {
    const info = this.state.sourceFormats.find(
      (f) => f.slug === this.state.sourceFormatSlug,
    );
    if (info?.minimal_example) {
      this.setState({ sourceInputText: info.minimal_example });
    }
  };

  convertSourceToDiagram = async () => {
    const { sourceFormatSlug, sourceInputText } = this.state;
    if (!sourceInputText.trim()) {
      message.warning(this.t("sourceEmptyWarning"));
      return;
    }
    this.setState({ sourceConverting: true });
    try {
      const { data } = await axios.post<{
        format: string;
        language: SourceChartType;
        source: string;
      }>("./api/sources/convert", {
        format: sourceFormatSlug,
        input: sourceInputText,
      });
      const targetLang = asSourceChartType(data.language) || "mermaid";
      const opts = this.applyThemeFontCompact({
        type: targetLang,
        source: data.source,
      });
      this.setState(
        {
          currentChartType: "",
          editorMode: "source",
          sourceChartType: targetLang,
          sourceOptions: opts,
          sourceModalOpen: false,
          galleryExpanded: false,
          jsonError: "",
          sourceConverting: false,
        },
        () => {
          this.setEditorValue(data.source, sourceEditorLang(targetLang));
          this.syncUrlHash("", { clearShortParam: true });
          const badge = SOURCE_CHART_META[targetLang]?.badge || targetLang;
          message.success(`${this.t("convertSuccess")} ${badge}`);
          void this.generateChart({ silentJsonError: false });
        },
      );
    } catch (err: any) {
      this.setState({ sourceConverting: false });
      const raw = err?.response?.data;
      const msg =
        (typeof raw === "object" && raw?.message) ||
        err?.message ||
        this.t("convertFailed");
      message.error(msg, 8);
    }
  };

  renderSourceConvertModal() {
    const {
      sourceModalOpen,
      sourceFormats,
      sourceFormatSlug,
      sourceInputText,
      sourceConverting,
    } = this.state;
    const selected = sourceFormats.find((f) => f.slug === sourceFormatSlug);
    const selectOptions = sourceFormats.map((f) => ({
      value: f.slug,
      label: `${f.slug} → ${f.target_language}`,
    }));
    return (
      <Modal
        title={this.t("importSourceTitle")}
        open={sourceModalOpen}
        onCancel={this.closeSourceModal}
        width={680}
        footer={[
          <Button
            key="sample"
            onClick={this.loadSourceSample}
            disabled={!selected}
          >
            {this.t("loadSample")}
          </Button>,
          <Button key="cancel" onClick={this.closeSourceModal}>
            {this.t("editorCollapse")}
          </Button>,
          <Button
            key="convert"
            type="primary"
            loading={sourceConverting}
            onClick={() => void this.convertSourceToDiagram()}
          >
            {this.t("convertAndPreview")}
          </Button>,
        ]}
      >
        <p className="mcp-lead">{this.t("importSourceLead")}</p>
        <section className="mcp-section">
          <div className="mcp-label">{this.t("sourceFormatLabel")}</div>
          <Select
            style={{ width: "100%" }}
            value={sourceFormatSlug}
            options={selectOptions}
            onChange={(nextSlug) =>
              this.setState({ sourceFormatSlug: nextSlug })
            }
          />
          {selected?.description && (
            <p className="mcp-note" style={{ marginTop: 6, marginBottom: 0 }}>
              {selected.description}
            </p>
          )}
        </section>
        <section className="mcp-section" style={{ marginBottom: 0 }}>
          <Input.TextArea
            rows={11}
            value={sourceInputText}
            placeholder={this.t("sourceInputPlaceholder")}
            onChange={(e) => this.setState({ sourceInputText: e.target.value })}
            style={{
              fontFamily:
                '"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace',
              fontSize: 12.5,
            }}
          />
        </section>
      </Modal>
    );
  }

  async copyChartOutput() {
    const { format, svg, imageData } = this.state;
    const hasPreview =
      (format === "svg" && Boolean(svg)) ||
      (format !== "svg" && Boolean(imageData));
    if (!hasPreview) {
      message.warning(this.t("nothingToCopy"));
      return;
    }
    try {
      if (format === "svg") {
        await navigator.clipboard.writeText(svg);
        message.success(this.t("svgCopied"));
        return;
      }
      if (format === "pdf") {
        message.info(this.t("copyPdfUnsupported"));
        return;
      }
      const res = await fetch(imageData);
      const blob = await res.blob();
      const type = blob.type || `image/${format}`;
      if (typeof ClipboardItem !== "undefined" && navigator.clipboard.write) {
        await navigator.clipboard.write([new ClipboardItem({ [type]: blob })]);
        message.success(this.t("imageCopied"));
      } else {
        message.info(this.t("copyImageUnsupported"));
      }
    } catch (err: any) {
      message.error(err?.message || this.t("copyFailed"), 8);
    }
  }

  downloadChart() {
    const { format, svg, imageData, currentChartType, renderedScale } =
      this.state;
    const ext = format === "jpeg" ? "jpg" : format;
    const scaleSuffix =
      format !== "svg" && format !== "pdf" && renderedScale > 1
        ? `@${renderedScale}x`
        : "";
    const name = `${currentChartType || "chart"}${scaleSuffix}.${ext}`;
    if (format === "svg") {
      if (!svg) {
        message.warning(this.t("noSvgToDownload"));
        return;
      }
      const blob = new Blob([svg], { type: "image/svg+xml;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = name;
      a.click();
      URL.revokeObjectURL(url);
      return;
    }
    if (!imageData) {
      message.warning(this.t("noImageToDownload"));
      return;
    }
    const a = document.createElement("a");
    a.href = imageData;
    a.download = name;
    a.click();
  }

  async generateChart(opts?: { silentJsonError?: boolean }) {
    const silent = opts?.silentJsonError ?? false;
    const value = this.getChartOption(silent);
    if (!value) {
      return;
    }
    const requestId = ++this.chartRequestId;
    let isSvg = true;
    const { format, scale } = this.state;
    const isVector = format === "svg" || format === "pdf";
    const requestScale = isVector ? 1 : scale;
    let url = "./api/charts/svg";
    if (format !== "svg") {
      url =
        format === "pdf"
          ? "./api/charts/pdf"
          : `./api/charts/${format}?scale=${requestScale}`;
      isSvg = false;
    }
    const started = performance.now();
    try {
      this.setState({ processing: true });
      const config: AxiosRequestConfig = {};
      if (!isSvg) {
        config.responseType = "arraybuffer";
      }

      const { data } = await axios.post(url, value, config);
      if (requestId !== this.chartRequestId) {
        return;
      }
      let svg = "";
      let imageData = "";
      let w = Number(value.width) || 0;
      let h = Number(value.height) || 0;
      let pixelWidth = 0;
      let pixelHeight = 0;
      if (isSvg) {
        svg = data;
        if (w <= 0 || h <= 0) {
          const parsedSize = parseSvgSize(svg);
          if (w <= 0) w = parsedSize.width;
          if (h <= 0) h = parsedSize.height;
        }
        pixelWidth = w;
        pixelHeight = h;
      } else if (format === "pdf") {
        imageData = URL.createObjectURL(
          new Blob([data], { type: "application/pdf" }),
        );
        if (w <= 0 || h <= 0) {
          const parsedSize = parsePdfMediaBox(data);
          if (w <= 0) w = parsedSize.width;
          if (h <= 0) h = parsedSize.height;
        }
        pixelWidth = w;
        pixelHeight = h;
      } else {
        const base64 = btoa(
          new Uint8Array(data).reduce(
            (acc, byte) => acc + String.fromCharCode(byte),
            "",
          ),
        );
        imageData = `data:image/${format};base64,${base64}`;
        if (w > 0 && h > 0) {
          pixelWidth = Math.round(w * requestScale);
          pixelHeight = Math.round(h * requestScale);
        }
      }
      const renderMs = Math.round(performance.now() - started);
      const outputBytes = isSvg
        ? new TextEncoder().encode(svg).length
        : (data as ArrayBuffer).byteLength;
      this.revokeImageBlobUrl(this.state.imageData);
      this.setState({
        svg,
        imageData,
        width: w,
        height: h,
        pixelWidth,
        pixelHeight,
        renderedScale: requestScale,
        renderMs,
        outputBytes,
        lastOkAt: Date.now(),
      });
    } catch (err: any) {
      if (requestId !== this.chartRequestId) {
        return;
      }
      let msg = err?.message as string;
      const axiosErr = err as AxiosError;
      if (axiosErr?.response?.data) {
        const raw = axiosErr.response.data as ArrayBuffer | { message: string };
        if (raw instanceof ArrayBuffer) {
          try {
            const parsed = JSON.parse(new TextDecoder().decode(raw)) as {
              message?: string;
            };
            msg = parsed.message || msg;
          } catch {
            // keep original message
          }
        } else {
          msg = raw.message || msg;
        }
      }
      message.error(msg || this.t("renderFailed"), 10);
    } finally {
      if (requestId === this.chartRequestId) {
        this.setState({ processing: false });
      }
    }
  }

  displayCategories(filterFeatured = true): DisplayCategory[] {
    const { categories, featuredIds, examplesById, lang, galleryQuery } =
      this.state;
    const regular: DisplayCategory[] = categories.map((cat) => ({
      key: cat.key,
      title: lang === "en" ? cat.title_en : cat.title_zh,
      items: cat.items,
    }));

    const q = galleryQuery.trim().toLowerCase();
    if (!q) {
      if (!filterFeatured) {
        return regular;
      }
      const featuredItems = featuredIds
        .map((id) => examplesById[id])
        .filter((item): item is ExampleItem => Boolean(item));
      const featuredCat: DisplayCategory = {
        key: "featured",
        title: this.t("categoryFeatured"),
        isFeatured: true,
        items: featuredItems,
      };
      return featuredItems.length ? [featuredCat, ...regular] : regular;
    }

    return regular
      .map((cat) => ({
        ...cat,
        items: cat.items.filter((item) =>
          [
            item.label_zh,
            item.label_en,
            item.short,
            item.hint_zh,
            item.hint_en,
            item.id,
            item.chart_type,
            item.diagram_type,
          ].some((text) => text?.toLowerCase().includes(q)),
        ),
      }))
      .filter((cat) => cat.items.length > 0);
  }

  totalExampleCount() {
    return Object.keys(this.state.examplesById).length;
  }

  resolveGalleryCategory(raw: string): string {
    return normalizeGalleryCategoryKey(
      raw,
      this.state.categories.map((cat) => cat.key),
      this.state.examplesLoaded,
    );
  }

  syncUrlHash(
    nextHash: string,
    options?: { replace?: boolean; clearShortParam?: boolean },
  ) {
    const url = new URL(window.location.href);
    if (options?.clearShortParam) {
      url.searchParams.delete("s");
    }
    url.hash = nextHash;
    const target = `${url.pathname}${url.search}${url.hash}`;
    const current = `${window.location.pathname}${window.location.search}${window.location.hash}`;
    if (target === current) {
      return;
    }
    if (options?.replace) {
      window.history.replaceState(null, "", target);
    } else {
      window.history.pushState(null, "", target);
    }
  }

  underlyingViewHash(
    galleryExpanded = this.state.galleryExpanded,
    galleryCategory = this.state.galleryCategory,
    chartId = this.state.currentChartType,
  ): string {
    if (galleryExpanded) {
      return formatHashRoute({ kind: "gallery", category: galleryCategory });
    }
    if (chartId) {
      return formatHashRoute({ kind: "chart", id: chartId });
    }
    return "";
  }

  openWorkbench = () => {
    this.setState({
      galleryExpanded: false,
      mobileNavOpen: false,
      mcpOpen: false,
    });
    this.syncUrlHash(
      this.underlyingViewHash(
        false,
        this.state.galleryCategory,
        this.state.currentChartType,
      ),
    );
  };

  openGallery = (category?: string) => {
    const nextCat = this.resolveGalleryCategory(
      category ?? this.state.galleryCategory,
    );
    this.setState({
      galleryExpanded: true,
      mobileNavOpen: false,
      mcpOpen: false,
      galleryCategory: nextCat,
    });
    this.syncUrlHash(formatHashRoute({ kind: "gallery", category: nextCat }), {
      clearShortParam: true,
    });
  };

  selectGalleryCategory = (category: string) => {
    const nextCat = this.resolveGalleryCategory(category);
    this.setState({ galleryCategory: nextCat });
    this.persistPrefs({ galleryCategory: nextCat });
    this.syncUrlHash(formatHashRoute({ kind: "gallery", category: nextCat }), {
      clearShortParam: true,
    });
  };

  openMcpModal = () => {
    this.setState({ mcpOpen: true });
    this.syncUrlHash("#mcp");
  };

  closeMcpModal = () => {
    this.setState({ mcpOpen: false });
    this.syncUrlHash(this.underlyingViewHash());
  };

  handleLocationChange = () => {
    const route = parseHashRoute(window.location.hash);
    const {
      galleryExpanded,
      galleryCategory,
      mcpOpen,
      currentChartType,
      examplesById,
    } = this.state;

    if (route.kind === "gallery") {
      const validCat = this.resolveGalleryCategory(route.category);
      if (galleryExpanded && galleryCategory === validCat && !mcpOpen) {
        return;
      }
      this.setState({
        galleryExpanded: true,
        galleryCategory: validCat,
        mcpOpen: false,
        mobileNavOpen: false,
      });
      return;
    }

    if (route.kind === "mcp") {
      if (mcpOpen) {
        return;
      }
      this.setState({ mcpOpen: true });
      return;
    }

    if (route.kind === "chart") {
      if (examplesById[route.id]) {
        if (!galleryExpanded && !mcpOpen && currentChartType === route.id) {
          return;
        }
        if (currentChartType === route.id) {
          this.setState({
            galleryExpanded: false,
            mcpOpen: false,
            mobileNavOpen: false,
          });
          return;
        }
        this.setState(
          {
            galleryExpanded: false,
            mcpOpen: false,
            mobileNavOpen: false,
            currentChartType: route.id,
          },
          () => {
            this.changeChartOption(route.id);
          },
        );
        return;
      }
      if (galleryExpanded || mcpOpen) {
        this.setState({
          galleryExpanded: false,
          mcpOpen: false,
          mobileNavOpen: false,
        });
      }
      return;
    }

    if (galleryExpanded || mcpOpen) {
      this.setState({
        galleryExpanded: false,
        mcpOpen: false,
        mobileNavOpen: false,
      });
    }
  };

  selectExample(exampleId: string, closeGallery = false) {
    this.setState(
      (s) => ({
        currentChartType: exampleId,
        mobileNavOpen: false,
        mcpOpen: false,
        galleryExpanded: closeGallery ? false : s.galleryExpanded,
      }),
      () => {
        this.changeChartOption(exampleId);
        this.syncUrlHash(formatHashRoute({ kind: "chart", id: exampleId }), {
          clearShortParam: true,
        });
      },
    );
  }

  render(): ReactNode {
    const {
      uiTheme,
      splitMode,
      editorWidthPct,
      mobileNavOpen,
      svg,
      imageData,
      width,
      height,
      pixelWidth,
      pixelHeight,
      format,
      scale,
      renderedScale,
      processing,
      fontFamilies,
      version,
      simply,
      examplesLoaded,
      examplesById,
      currentChartType,
      editorMode,
      sourceChartType,
      themes,
      galleryQuery,
      galleryExpanded,
      galleryCategory,
      editorHeight,
      editorCollapsed,
      jsonError,
      renderMs,
      outputBytes,
      previewFit,
      compact,
      lang,
    } = this.state;
    const t = this.t;

    const dark = uiTheme === "dark";
    const hasPreview =
      (format === "svg" && Boolean(svg)) ||
      (format !== "svg" && Boolean(imageData));
    const current = examplesById[currentChartType];
    const currentText = current ? itemText(current, lang) : null;
    const activeSourceType =
      asSourceChartType(current?.chart_type) || sourceChartType;
    const isSourceChart = activeSourceType !== null;
    const sourceMeta = activeSourceType
      ? SOURCE_CHART_META[activeSourceType]
      : null;
    const sourceLabel = sourceMeta ? sourceMeta.badge : "";
    const sourceTitle = sourceMeta
      ? lang === "en"
        ? sourceMeta.titleEn
        : sourceMeta.titleZh
      : t("jsonOptions");
    const sourceTooltip =
      activeSourceType === "mermaid"
        ? t("mermaidModeTooltip")
        : activeSourceType === "dot"
          ? t("dotModeTooltip")
          : t("sourceModeTooltip");
    const sidebarCategories = this.displayCategories(true);
    const totalCount = this.totalExampleCount();
    const runShortcut = isMac() ? "⌘↵" : "Ctrl+↵";

    const familyOptions = fontFamilies.map((item) => ({
      label: item,
      value: item,
    }));
    const themeOptions = themes.map((item) => ({
      label: item.substring(0, 1).toUpperCase() + item.substring(1),
      value: item,
    }));

    const isRaster = format !== "svg" && format !== "pdf";
    const logicalWidth =
      width > 0
        ? width
        : pixelWidth > 0
          ? Math.round(pixelWidth / (isRaster ? renderedScale : 1))
          : 0;
    const logicalHeight =
      height > 0
        ? height
        : pixelHeight > 0
          ? Math.round(pixelHeight / (isRaster ? renderedScale : 1))
          : 0;
    const sizeLabel =
      isRaster && pixelWidth > 0 && pixelHeight > 0
        ? `${pixelWidth}×${pixelHeight}`
        : logicalWidth > 0 && logicalHeight > 0
          ? `${logicalWidth}×${logicalHeight}`
          : "auto";
    const fitWidth =
      previewFit && logicalWidth > 0 && logicalHeight > 0
        ? `min(${logicalWidth * (isRaster ? 1 : 2)}px, 100cqw, 100cqh * ${(logicalWidth / logicalHeight).toFixed(4)})`
        : !previewFit && isRaster && logicalWidth > 0
          ? `${logicalWidth}px`
          : undefined;
    const formatLabel = isRaster
      ? `${format.toUpperCase()} ${renderedScale}×`
      : format.toUpperCase();

    const metaParts: string[] = [formatLabel, sizeLabel];
    if (renderMs != null && !processing) {
      metaParts.push(`${renderMs} ms`);
    }
    if (outputBytes != null && !processing) {
      metaParts.push(formatBytes(outputBytes));
    }
    const metaLine = metaParts.join(" · ");

    const allRegularCats = this.displayCategories(false);
    const featuredCategory = sidebarCategories.find((c) => c.isFeatured);
    const galleryFilterTabs: Array<{
      key: string;
      title: string;
      count: number;
    }> = [{ key: "all", title: t("categoryAll"), count: totalCount }];
    if (!galleryQuery.trim() && featuredCategory) {
      galleryFilterTabs.push({
        key: "featured",
        title: featuredCategory.title,
        count: featuredCategory.items.length,
      });
    }
    for (const cat of this.state.categories) {
      galleryFilterTabs.push({
        key: cat.key,
        title: lang === "en" ? cat.title_en : cat.title_zh,
        count: cat.items.length,
      });
    }

    const activeGalleryCategory = galleryFilterTabs.some(
      (tab) => tab.key === galleryCategory,
    )
      ? galleryCategory
      : "all";

    let gallerySections: DisplayCategory[];
    if (galleryQuery.trim()) {
      gallerySections =
        activeGalleryCategory === "all" || activeGalleryCategory === "featured"
          ? allRegularCats
          : allRegularCats.filter((c) => c.key === activeGalleryCategory);
    } else if (activeGalleryCategory === "all") {
      gallerySections = allRegularCats;
    } else if (activeGalleryCategory === "featured") {
      gallerySections = featuredCategory ? [featuredCategory] : [];
    } else {
      gallerySections = allRegularCats.filter(
        (c) => c.key === activeGalleryCategory,
      );
    }

    const visibleGalleryCount = gallerySections.reduce(
      (sum, s) => sum + s.items.length,
      0,
    );

    const WorkbenchTitleTag = galleryExpanded ? "div" : "h1";
    const isHorizontalDesktop = splitMode === "horizontal";
    const editorPaneStyle =
      isHorizontalDesktop && !editorCollapsed
        ? { flexBasis: `${editorWidthPct}%` }
        : !isHorizontalDesktop
          ? { height: editorCollapsed ? 40 : editorHeight }
          : undefined;

    return (
      <ConfigProvider
        locale={lang === "zh" ? zhCN : enUS}
        theme={{
          algorithm: dark ? darkAlgorithm : defaultAlgorithm,
          token: {
            borderRadius: 6,
            controlHeight: 32,
            colorPrimary: dark ? "#f4f4f5" : "#18181b",
            colorBgContainer: dark ? "#161618" : "#ffffff",
            colorBgElevated: dark ? "#1e1e22" : "#ffffff",
            colorBorder: dark ? "#3f3f46" : "#cfd3d8",
            colorText: dark ? "#f4f4f5" : "#131416",
            colorTextSecondary: dark ? "#a1a1aa" : "#575b61",
            fontFamily:
              '"IBM Plex Sans", system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif',
          },
          components: {
            Button: {
              primaryShadow: "none",
              defaultShadow: "none",
              dangerShadow: "none",
              colorPrimary: dark ? "#f4f4f5" : "#18181b",
              primaryColor: dark ? "#111113" : "#ffffff",
            },
            Switch: {
              colorPrimary: "#1b6c80",
              colorPrimaryHover: "#15596a",
            },
          },
        }}
      >
        <div className="app-shell">
          <header className="topbar">
            <div className="topbar-left">
              {!galleryExpanded && (
                <Tooltip title={t("examplesDrawerTooltip")}>
                  <Button
                    type="text"
                    size="small"
                    className="mobile-nav-trigger"
                    aria-label={t("examplesDrawerTooltip")}
                    aria-expanded={mobileNavOpen}
                    onClick={() =>
                      this.setState({ mobileNavOpen: !mobileNavOpen })
                    }
                  >
                    <SidebarToggleIcon />
                  </Button>
                </Tooltip>
              )}

              <div className="brand">
                <BrandMark />
                <span className="brand-name">charts-rs</span>
                {version && (
                  <span className="brand-version num">v{version}</span>
                )}
              </div>

              <nav className="topbar-tabs" aria-label="Workspace mode">
                <button
                  type="button"
                  className={`topbar-tab${!galleryExpanded ? " active" : ""}`}
                  onClick={this.openWorkbench}
                >
                  {t("tabWorkbench")}
                </button>
                <button
                  type="button"
                  className={`topbar-tab${galleryExpanded ? " active" : ""}`}
                  onClick={() => this.openGallery()}
                >
                  <span>{t("tabGallery")}</span>
                  {totalCount > 0 && (
                    <span className="tab-count num">{totalCount}</span>
                  )}
                </button>
              </nav>
            </div>

            <div className="topbar-right">
              <Tooltip title={t("workflowTooltip")}>
                <Button
                  type="text"
                  className="topbar-btn"
                  onClick={this.openWorkflowModal}
                >
                  {t("workflow")}
                </Button>
              </Tooltip>

              <Tooltip title={t("mcpTooltip")}>
                <Button
                  type="text"
                  className="topbar-btn"
                  onClick={this.openMcpModal}
                >
                  MCP
                </Button>
              </Tooltip>

              <Tooltip
                title={t(dark ? "themeLightTooltip" : "themeDarkTooltip")}
              >
                <Button
                  type="text"
                  className="topbar-icon-btn"
                  aria-label={t(
                    dark ? "themeLightTooltip" : "themeDarkTooltip",
                  )}
                  onClick={this.toggleUiTheme}
                >
                  <ThemeIcon uiTheme={uiTheme} />
                </Button>
              </Tooltip>

              <Tooltip title={t("switchLangTooltip")}>
                <Button
                  type="text"
                  className="topbar-btn num"
                  lang={lang === "zh" ? "en" : "zh-CN"}
                  onClick={() => this.setLang(lang === "zh" ? "en" : "zh")}
                >
                  {t("switchLang")}
                </Button>
              </Tooltip>

              <GithubLink lang={lang} />
            </div>
          </header>

          <nav className="mobile-mode-bar" aria-label="Workspace mode">
            <button
              type="button"
              className={`topbar-tab${!galleryExpanded ? " active" : ""}`}
              onClick={this.openWorkbench}
            >
              {t("tabWorkbench")}
            </button>
            <button
              type="button"
              className={`topbar-tab${galleryExpanded ? " active" : ""}`}
              onClick={() => this.openGallery()}
            >
              <span>{t("tabGallery")}</span>
              {totalCount > 0 && (
                <span className="tab-count num">{totalCount}</span>
              )}
            </button>
          </nav>

          {/* ---------- Workbench View (kept mounted so Monaco preserves state) ---------- */}
          <div
            className={`workbench-frame${galleryExpanded ? " is-hidden" : ""}`}
          >
            {mobileNavOpen && (
              <div
                className="sidebar-backdrop"
                onClick={() => this.setState({ mobileNavOpen: false })}
                aria-hidden="true"
              />
            )}

            <aside className={`sidebar${mobileNavOpen ? " is-open" : ""}`}>
              <div className="sidebar-search">
                <Input.Search
                  allowClear
                  placeholder={t("searchPlaceholder")}
                  value={galleryQuery}
                  onChange={(e) =>
                    this.setState({ galleryQuery: e.target.value })
                  }
                />
              </div>

              <div className="sidebar-scroll" ref={this.galleryScrollRef}>
                {!examplesLoaded && (
                  <div className="sidebar-empty">{t("loadingExamples")}</div>
                )}
                {examplesLoaded && sidebarCategories.length === 0 && (
                  <div className="sidebar-empty">{t("galleryEmpty")}</div>
                )}
                {sidebarCategories.map((cat) => (
                  <div className="nav-group" key={cat.key}>
                    <div className="nav-group-head">
                      <span className="nav-group-title">{cat.title}</span>
                      <span className="nav-group-count num">
                        {cat.items.length}
                      </span>
                    </div>
                    <div className="nav-group-items">
                      {cat.items.map((item) => {
                        const active = item.id === currentChartType;
                        const text = itemText(item, lang);
                        return (
                          <button
                            type="button"
                            key={`${cat.key}:${item.id}`}
                            className={`nav-item${active ? " active" : ""}`}
                            aria-current={active ? "true" : undefined}
                            title={text.hint}
                            onClick={() => this.selectExample(item.id, false)}
                          >
                            <span className="nav-item-icon">
                              <ChartGlyph kind={item.glyph} size={15} />
                            </span>
                            <span className="nav-item-label">{text.label}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                ))}
              </div>
            </aside>

            <main className="sheet workbench-sheet">
              <div className="sheet-head">
                <div className="sheet-title-group">
                  <WorkbenchTitleTag className="sheet-title">
                    {currentText?.label || t("preview")}
                  </WorkbenchTitleTag>
                  {currentText?.hint && (
                    <span className="sheet-desc" title={currentText.hint}>
                      {currentText.hint}
                    </span>
                  )}
                </div>

                <div
                  className={`sheet-controls${isRaster ? " has-scale" : ""}`}
                >
                  <Select
                    style={{ width: 146 }}
                    prefix={<span className="select-prefix">{t("theme")}</span>}
                    options={themeOptions}
                    value={this.state.theme}
                    popupMatchSelectWidth={false}
                    onChange={(nextTheme) => this.setChartTheme(nextTheme)}
                  />

                  <Select
                    style={{ width: 154 }}
                    prefix={<span className="select-prefix">{t("font")}</span>}
                    value={this.state.fontFamily || "Roboto"}
                    options={
                      familyOptions.length
                        ? familyOptions
                        : [{ label: "Roboto", value: "Roboto" }]
                    }
                    popupMatchSelectWidth={false}
                    onChange={(fontFamily) => {
                      this.setState({ fontFamily }, () => {
                        this.persistPrefs({ fontFamily });
                        this.refreshChartOption();
                      });
                    }}
                  />

                  <Select
                    style={{ width: 120 }}
                    prefix={
                      <span className="select-prefix">{t("format")}</span>
                    }
                    options={formatOptions}
                    value={format}
                    popupMatchSelectWidth={false}
                    onChange={(nextFormat) => {
                      this.revokeImageBlobUrl(this.state.imageData);
                      this.setState(
                        { format: nextFormat, svg: "", imageData: "" },
                        () => {
                          this.persistPrefs({ format: nextFormat });
                          void this.generateChart({ silentJsonError: true });
                        },
                      );
                    }}
                  />

                  {isRaster && (
                    <Tooltip title={t("scaleTooltip")}>
                      <Select
                        style={{ width: 106 }}
                        prefix={
                          <span className="select-prefix">{t("scale")}</span>
                        }
                        options={scaleOptions}
                        value={scale}
                        popupMatchSelectWidth={false}
                        onChange={(nextScale) => {
                          const normalized = normalizeScale(nextScale);
                          this.setState({ scale: normalized }, () => {
                            this.persistPrefs({ scale: normalized });
                            void this.generateChart({ silentJsonError: true });
                          });
                        }}
                      />
                    </Tooltip>
                  )}

                  <Tooltip
                    title={t(
                      splitMode === "horizontal"
                        ? "splitVerticalTooltip"
                        : "splitHorizontalTooltip",
                    )}
                  >
                    <Button
                      className="ctrl-icon-btn split-toggle-btn"
                      aria-label={t(
                        splitMode === "horizontal"
                          ? "splitVerticalTooltip"
                          : "splitHorizontalTooltip",
                      )}
                      onClick={this.toggleSplitMode}
                    >
                      <SplitIcon splitMode={splitMode} />
                    </Button>
                  </Tooltip>

                  <Tooltip title={t("copyLinkTooltip")}>
                    <Button onClick={() => this.generateAndCopy()}>
                      {t("copyLink")}
                    </Button>
                  </Tooltip>

                  <Tooltip title={`${t("runTooltip")} (${runShortcut})`}>
                    <Button
                      type="primary"
                      className="run-btn"
                      loading={processing}
                      onClick={() =>
                        this.generateChart({ silentJsonError: false })
                      }
                    >
                      {t("run")}
                      <span className="btn-kbd num">{runShortcut}</span>
                    </Button>
                  </Tooltip>
                </div>
              </div>

              <div
                ref={this.splitStageRef}
                className={`split-stage ${
                  isHorizontalDesktop ? "is-horizontal" : "is-vertical"
                }${editorCollapsed ? " is-editor-collapsed" : ""}`}
              >
                <section
                  className={`editor-pane${editorCollapsed ? " is-collapsed" : ""}`}
                  style={editorPaneStyle}
                >
                  <div className="pane-toolbar editor-toolbar">
                    <div className="pane-title-row">
                      <span className="pane-title">
                        {editorMode === "source"
                          ? sourceTitle
                          : t("jsonOptions")}
                      </span>
                      {jsonError ? (
                        <span className="meta-error" title={jsonError}>
                          {t("parseError")}
                        </span>
                      ) : (
                        <span className="pane-hint num">auto · 480ms</span>
                      )}
                    </div>

                    <div className="editor-tools">
                      <Tooltip title={t("importSourceTooltip")}>
                        <Button
                          size="small"
                          type="text"
                          className="pane-text-btn"
                          onClick={this.openSourceModal}
                        >
                          {t("importSource")}
                        </Button>
                      </Tooltip>

                      {isSourceChart && (
                        <Tooltip title={sourceTooltip}>
                          <div
                            className="editor-mode-toggle"
                            role="group"
                            aria-label={sourceTooltip}
                          >
                            <button
                              type="button"
                              className={`editor-mode-btn${editorMode === "source" ? " active" : ""}`}
                              onClick={() => this.switchEditorMode("source")}
                            >
                              {sourceLabel}
                            </button>
                            <button
                              type="button"
                              className={`editor-mode-btn${editorMode === "json" ? " active" : ""}`}
                              onClick={() => this.switchEditorMode("json")}
                            >
                              {t("editorModeJson")}
                            </button>
                          </div>
                        </Tooltip>
                      )}

                      <Tooltip title={t("compactTooltip")}>
                        <span className="switch-pair">
                          <Switch
                            size="small"
                            checked={compact}
                            onChange={(value) => this.setCompact(value)}
                          />
                          <span className="switch-label">{t("compactOn")}</span>
                        </span>
                      </Tooltip>

                      {!(isSourceChart && editorMode === "source") && (
                        <Tooltip title={t("simpleTooltip")}>
                          <span className="switch-pair">
                            <Switch
                              size="small"
                              checked={simply}
                              onChange={(value) => {
                                this.setState({ simply: value }, () => {
                                  this.persistPrefs({ simply: value });
                                  this.changeChartOption(currentChartType);
                                });
                              }}
                            />
                            <span className="switch-label">
                              {t("simpleOn")}
                            </span>
                          </span>
                        </Tooltip>
                      )}

                      <Button
                        size="small"
                        type="text"
                        className="pane-text-btn"
                        onClick={() => {
                          this.setState(
                            (s) => ({
                              editorCollapsed: !s.editorCollapsed,
                            }),
                            () => {
                              this.persistPrefs({
                                editorCollapsed: this.state.editorCollapsed,
                              });
                              requestAnimationFrame(() => {
                                this.state.editor?.layout();
                              });
                            },
                          );
                        }}
                      >
                        {t(editorCollapsed ? "editorExpand" : "editorCollapse")}
                      </Button>
                    </div>
                  </div>

                  {jsonError && !editorCollapsed && (
                    <div className="editor-error" title={jsonError}>
                      <span className="editor-error-label">JSON</span>
                      {jsonError}
                    </div>
                  )}

                  <div
                    className="editor-body"
                    ref={this.editorDom}
                    style={{
                      display: editorCollapsed ? "none" : "block",
                    }}
                  />
                </section>

                {!editorCollapsed && (
                  <div
                    className={`split-handle ${
                      isHorizontalDesktop ? "is-horizontal" : "is-vertical"
                    }`}
                    onMouseDown={this.handleResizeStart}
                    title={t("resizeEditor")}
                    role="separator"
                    aria-orientation={
                      isHorizontalDesktop ? "vertical" : "horizontal"
                    }
                  />
                )}

                <section className="preview-pane">
                  <div className="pane-toolbar preview-toolbar">
                    <div className="preview-meta num">
                      <span
                        className={`status-dot${
                          jsonError
                            ? " is-error"
                            : processing
                              ? " is-busy"
                              : hasPreview
                                ? " is-ready"
                                : ""
                        }`}
                        aria-hidden="true"
                      />
                      <span className="meta-text">{metaLine}</span>
                      {processing && (
                        <span className="meta-state">{t("rendering")}</span>
                      )}
                      {jsonError && (
                        <span className="meta-error" title={jsonError}>
                          {t("jsonError")}
                        </span>
                      )}
                    </div>

                    <div className="preview-actions">
                      <Tooltip
                        title={t(
                          previewFit ? "actualSizeTooltip" : "fitTooltip",
                        )}
                      >
                        <Button
                          size="small"
                          type="text"
                          className="pane-text-btn num"
                          disabled={!hasPreview}
                          onClick={() => {
                            const next = !previewFit;
                            this.setState({ previewFit: next });
                            this.persistPrefs({ previewFit: next });
                          }}
                        >
                          {previewFit ? t("fit") : "1:1"}
                        </Button>
                      </Tooltip>

                      <Tooltip
                        title={
                          format === "svg"
                            ? t("copySvgTooltip")
                            : format === "pdf"
                              ? t("copyPdfUnsupported")
                              : t("copyImageTooltip")
                        }
                      >
                        <Button
                          size="small"
                          type="text"
                          className="pane-text-btn"
                          disabled={!hasPreview || format === "pdf"}
                          onClick={() => this.copyChartOutput()}
                        >
                          {t("copy")}
                        </Button>
                      </Tooltip>

                      <Tooltip title={t("downloadTooltip")}>
                        <Button
                          size="small"
                          type="text"
                          className="pane-text-btn"
                          disabled={!hasPreview}
                          onClick={() => this.downloadChart()}
                        >
                          {t("download")}
                        </Button>
                      </Tooltip>
                    </div>
                  </div>

                  <div
                    className={`preview-viewport${previewFit ? " is-fit" : " is-actual"}`}
                  >
                    {processing && (
                      <div className="preview-loading">
                        <Spin description={t("generating")} />
                      </div>
                    )}

                    {!hasPreview && !processing && (
                      <div className="preview-empty">
                        <div className="empty-title">{t("emptyTitle")}</div>
                        <div className="empty-desc">
                          {lang === "zh" ? (
                            <>
                              从左侧目录挑选图表类型，或直接编辑左侧配置。修改后约
                              0.5s 自动渲染，也可按{" "}
                              <kbd className="kbd num">{runShortcut}</kbd>{" "}
                              手动运行。
                            </>
                          ) : (
                            <>
                              Pick an example from the sidebar, or edit the
                              options. Changes render after 0.5s, or press{" "}
                              <kbd className="kbd num">{runShortcut}</kbd>.
                            </>
                          )}
                        </div>
                      </div>
                    )}

                    {hasPreview && (
                      <div
                        className="preview-canvas"
                        style={
                          format !== "pdf" && fitWidth
                            ? { width: fitWidth }
                            : undefined
                        }
                      >
                        {format === "svg" ? (
                          <div
                            key={this.state.lastOkAt}
                            dangerouslySetInnerHTML={{ __html: svg }}
                          />
                        ) : format === "pdf" ? (
                          <iframe
                            key={this.state.lastOkAt}
                            className="preview-pdf"
                            src={imageData}
                            title={currentText?.label || t("preview")}
                            style={
                              logicalWidth > 0 && logicalHeight > 0
                                ? {
                                    aspectRatio: `${logicalWidth} / ${logicalHeight}`,
                                  }
                                : undefined
                            }
                          />
                        ) : (
                          <img
                            src={imageData}
                            alt={currentText?.label || t("preview")}
                            onLoad={(e) => {
                              const img = e.currentTarget;
                              if (
                                img.naturalWidth > 0 &&
                                img.naturalHeight > 0 &&
                                (img.naturalWidth !== pixelWidth ||
                                  img.naturalHeight !== pixelHeight)
                              ) {
                                this.setState({
                                  pixelWidth: img.naturalWidth,
                                  pixelHeight: img.naturalHeight,
                                  width: Math.round(
                                    img.naturalWidth / renderedScale,
                                  ),
                                  height: Math.round(
                                    img.naturalHeight / renderedScale,
                                  ),
                                });
                              }
                            }}
                          />
                        )}
                      </div>
                    )}
                  </div>
                </section>
              </div>
            </main>
          </div>

          {/* ---------- Fullscreen Gallery View ---------- */}
          {galleryExpanded && (
            <div className="gallery-frame">
              <main className="sheet gallery-sheet">
                <div className="gallery-sheet-head">
                  <div className="sheet-title-group">
                    <h1 className="sheet-title">{t("galleryHeading")}</h1>
                    <span className="sheet-desc">{t("galleryLead")}</span>
                  </div>

                  <div className="gallery-sheet-controls">
                    <Input.Search
                      className="gallery-search-input"
                      allowClear
                      placeholder={t("searchPlaceholder")}
                      value={galleryQuery}
                      onChange={(e) =>
                        this.setState({ galleryQuery: e.target.value })
                      }
                    />

                    <Select
                      style={{ width: 146 }}
                      prefix={
                        <span className="select-prefix">{t("theme")}</span>
                      }
                      options={themeOptions}
                      value={this.state.theme}
                      popupMatchSelectWidth={false}
                      onChange={(nextTheme) => this.setChartTheme(nextTheme)}
                    />

                    <Button onClick={this.openWorkbench}>
                      {t("backToWorkbench")}
                    </Button>
                  </div>
                </div>

                <div className="gallery-cat-bar">
                  <div className="gallery-cat-tabs" role="tablist">
                    {galleryFilterTabs.map((tab) => {
                      const active = tab.key === activeGalleryCategory;
                      return (
                        <button
                          type="button"
                          role="tab"
                          aria-selected={active}
                          key={tab.key}
                          className={`gallery-cat-tab${active ? " active" : ""}`}
                          onClick={() => this.selectGalleryCategory(tab.key)}
                        >
                          <span>{tab.title}</span>
                          <span className="tab-count num">{tab.count}</span>
                        </button>
                      );
                    })}
                  </div>
                  <span className="gallery-visible-count num">
                    {visibleGalleryCount}/{totalCount}
                  </span>
                </div>

                <div className="gallery-grid-scroll">
                  {!examplesLoaded && (
                    <div className="gallery-empty-state">
                      {t("loadingExamples")}
                    </div>
                  )}
                  {examplesLoaded && gallerySections.length === 0 && (
                    <div className="gallery-empty-state">
                      {t("galleryEmpty")}
                    </div>
                  )}
                  {gallerySections.map((section) => (
                    <section className="gallery-section" key={section.key}>
                      <div className="gallery-section-head">
                        <h2 className="gallery-section-title">
                          {section.title}
                        </h2>
                        <span className="gallery-section-count num">
                          {section.items.length}
                        </span>
                      </div>
                      <div className="gallery-grid">
                        {section.items.map((item) => {
                          const active = item.id === currentChartType;
                          const text = itemText(item, lang);
                          return (
                            <button
                              type="button"
                              key={`${section.key}:${item.id}`}
                              className={`gallery-card${active ? " active" : ""}`}
                              aria-current={active ? "true" : undefined}
                              onClick={() => this.selectExample(item.id, true)}
                            >
                              <ChartThumb
                                item={item}
                                themeName={this.state.theme}
                              />
                              <div className="gallery-card-meta">
                                <span className="gallery-card-title">
                                  {text.label}
                                </span>
                                <span className="gallery-card-hint">
                                  {text.hint}
                                </span>
                              </div>
                            </button>
                          );
                        })}
                      </div>
                    </section>
                  ))}
                </div>
              </main>
            </div>
          )}

          {this.renderMcpGuide()}
          {this.renderWorkflowModal()}
          {this.renderSourceConvertModal()}
        </div>
      </ConfigProvider>
    );
  }
}

export default App;
