/**
 * Zero-dependency language metadata lookup (`hljsLang`, `displayName`).
 *
 * Kept separate from `langDetect.ts` (which statically imports all 12
 * `@codemirror/lang-*` packs) so opening images, videos, audio, or PDFs never
 * pulls CodeMirror into the preview chunk.
 */

export interface LangMeta {
  /** highlight.js language alias — pass to hljs.highlight() */
  hljsLang: string;
  /** Display name shown in the status bar / language badge */
  displayName: string;
}

const LANG_META_MAP: Record<string, LangMeta> = {
  py: { hljsLang: "python", displayName: "Python" },
  pyw: { hljsLang: "python", displayName: "Python" },
  js: { hljsLang: "javascript", displayName: "JavaScript" },
  mjs: { hljsLang: "javascript", displayName: "JavaScript" },
  cjs: { hljsLang: "javascript", displayName: "JavaScript" },
  jsx: { hljsLang: "javascript", displayName: "JSX" },
  ts: { hljsLang: "typescript", displayName: "TypeScript" },
  tsx: { hljsLang: "typescript", displayName: "TSX" },
  html: { hljsLang: "html", displayName: "HTML" },
  htm: { hljsLang: "html", displayName: "HTML" },
  css: { hljsLang: "css", displayName: "CSS" },
  scss: { hljsLang: "scss", displayName: "SCSS" },
  less: { hljsLang: "less", displayName: "Less" },
  json: { hljsLang: "json", displayName: "JSON" },
  jsonc: { hljsLang: "json", displayName: "JSONC" },
  yaml: { hljsLang: "yaml", displayName: "YAML" },
  yml: { hljsLang: "yaml", displayName: "YAML" },
  toml: { hljsLang: "toml", displayName: "TOML" },
  xml: { hljsLang: "xml", displayName: "XML" },
  svg: { hljsLang: "xml", displayName: "SVG" },
  rs: { hljsLang: "rust", displayName: "Rust" },
  go: { hljsLang: "go", displayName: "Go" },
  c: { hljsLang: "c", displayName: "C" },
  h: { hljsLang: "c", displayName: "C Header" },
  cpp: { hljsLang: "cpp", displayName: "C++" },
  cc: { hljsLang: "cpp", displayName: "C++" },
  cxx: { hljsLang: "cpp", displayName: "C++" },
  hpp: { hljsLang: "cpp", displayName: "C++ Header" },
  java: { hljsLang: "java", displayName: "Java" },
  kt: { hljsLang: "kotlin", displayName: "Kotlin" },
  kts: { hljsLang: "kotlin", displayName: "Kotlin" },
  scala: { hljsLang: "scala", displayName: "Scala" },
  cs: { hljsLang: "csharp", displayName: "C#" },
  swift: { hljsLang: "swift", displayName: "Swift" },
  rb: { hljsLang: "ruby", displayName: "Ruby" },
  php: { hljsLang: "php", displayName: "PHP" },
  dart: { hljsLang: "dart", displayName: "Dart" },
  lua: { hljsLang: "lua", displayName: "Lua" },
  r: { hljsLang: "r", displayName: "R" },
  ex: { hljsLang: "elixir", displayName: "Elixir" },
  exs: { hljsLang: "elixir", displayName: "Elixir" },
  sh: { hljsLang: "bash", displayName: "Shell" },
  bash: { hljsLang: "bash", displayName: "Bash" },
  zsh: { hljsLang: "bash", displayName: "Zsh" },
  fish: { hljsLang: "bash", displayName: "Fish" },
  bat: { hljsLang: "batch", displayName: "Batch" },
  cmd: { hljsLang: "batch", displayName: "Batch" },
  ps1: { hljsLang: "powershell", displayName: "PowerShell" },
  sql: { hljsLang: "sql", displayName: "SQL" },
  md: { hljsLang: "markdown", displayName: "Markdown" },
  markdown: { hljsLang: "markdown", displayName: "Markdown" },
  rst: { hljsLang: "plaintext", displayName: "reStructured" },
  ini: { hljsLang: "ini", displayName: "INI" },
  conf: { hljsLang: "ini", displayName: "Config" },
  cfg: { hljsLang: "ini", displayName: "Config" },
  env: { hljsLang: "bash", displayName: "Env" },
  tf: { hljsLang: "plaintext", displayName: "Terraform" },
  tfvars: { hljsLang: "plaintext", displayName: "Terraform" },
  proto: { hljsLang: "protobuf", displayName: "Protobuf" },
  graphql: { hljsLang: "graphql", displayName: "GraphQL" },
  gql: { hljsLang: "graphql", displayName: "GraphQL" },
  dockerfile: { hljsLang: "dockerfile", displayName: "Dockerfile" },
  makefile: { hljsLang: "makefile", displayName: "Makefile" },
  txt: { hljsLang: "plaintext", displayName: "Plain Text" },
  log: { hljsLang: "plaintext", displayName: "Log" },
  csv: { hljsLang: "plaintext", displayName: "CSV" },
  tsv: { hljsLang: "plaintext", displayName: "TSV" },
  sol: { hljsLang: "javascript", displayName: "Solidity" },
  prisma: { hljsLang: "javascript", displayName: "Prisma" },
  zig: { hljsLang: "c", displayName: "Zig" },
  nim: { hljsLang: "python", displayName: "Nim" },
  tex: { hljsLang: "latex", displayName: "LaTeX" },
  latex: { hljsLang: "latex", displayName: "LaTeX" },
  bib: { hljsLang: "latex", displayName: "BibTeX" },
  v: { hljsLang: "verilog", displayName: "Verilog" },
  vhdl: { hljsLang: "vhdl", displayName: "VHDL" },
  asm: { hljsLang: "x86asm", displayName: "Assembly" },
  s: { hljsLang: "x86asm", displayName: "Assembly" },
  diff: { hljsLang: "diff", displayName: "Diff" },
  patch: { hljsLang: "diff", displayName: "Patch" },
  srt: { hljsLang: "plaintext", displayName: "Subtitles" },
  vtt: { hljsLang: "plaintext", displayName: "WebVTT" },
  gradle: { hljsLang: "java", displayName: "Gradle" },
  properties: { hljsLang: "ini", displayName: "Properties" },
};

const FALLBACK_META: LangMeta = {
  hljsLang: "plaintext",
  displayName: "Plain Text",
};

export function detectLangMeta(fileName: string): LangMeta {
  const lower = fileName.toLowerCase();
  const base = lower.split("/").pop() ?? lower;

  if (base === "dockerfile") return LANG_META_MAP.dockerfile;
  if (base === "makefile") return LANG_META_MAP.makefile;
  if (base === ".gitignore") return { hljsLang: "bash", displayName: "Git Ignore" };
  if (base === ".gitattributes") return { hljsLang: "bash", displayName: "Git Attributes" };
  if (base === ".npmrc") return { hljsLang: "ini", displayName: "npmrc" };
  if (base === ".nvmrc") return { hljsLang: "plaintext", displayName: "nvmrc" };
  if (base === ".env" || base.startsWith(".env.")) return LANG_META_MAP.env;
  if (base === ".editorconfig") return { hljsLang: "ini", displayName: "EditorConfig" };

  const parts = base.split(".");
  if (parts.length >= 2) {
    const ext = parts[parts.length - 1];
    return LANG_META_MAP[ext] ?? FALLBACK_META;
  }

  return FALLBACK_META;
}
