import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { nodePolyfills } from "vite-plugin-node-polyfills";
import path from "path";

const host = process.env.TAURI_DEV_HOST;
const isTauriBuild = Boolean(
  process.env.TAURI_ENV_PLATFORM || process.env.TAURI_STRIP_GRAMJS === "1"
);
const gramJsStubPath = path.resolve(
  import.meta.dirname,
  "./src/lib/telegram/gramjsStub.ts"
);
const noopShimPath = path.resolve(
  import.meta.dirname,
  "./src/lib/telegram/noopShim.ts"
);
const strippedTelegramFiles = new Set([
  path.resolve(import.meta.dirname, "./src/lib/telegram/client.ts"),
  path.resolve(import.meta.dirname, "./src/lib/telegram/uploader.ts"),
  path.resolve(import.meta.dirname, "./src/lib/telegram/srp-helper.ts"),
  path.resolve(import.meta.dirname, "./src/lib/telegram/qr-helper.ts"),
  path.resolve(import.meta.dirname, "./src/lib/telegram/pipelinedDownload.ts"),
]);
const bufferShimPath = path.resolve(
  import.meta.dirname,
  "./src/lib/telegram/buffer-shim.ts"
);
const strippedWrapperHintRe =
  /(client|uploader|srp-helper|qr-helper|pipelinedDownload|buffer-shim)(\.ts)?$/;

/**
 * Strips GramJS (`telegram`, `telegram/*`), Node `buffer` imports, and legacy
 * GramJS wrapper modules out of native Tauri Vite builds while leaving web
 * builds (`teledrive.space`) and Vitest untouched.
 */
function stripGramJsForTauri() {
  return {
    name: "teledrive-strip-gramjs-tauri",
    enforce: "pre" as const,
    async resolveId(
      this: {
        resolve: (
          source: string,
          importer?: string,
          options?: { skipSelf?: boolean }
        ) => Promise<{ id: string } | null>;
      },
      source: string,
      importer?: string
    ) {
      if (importer === gramJsStubPath || importer === noopShimPath) {
        return null;
      }
      if (
        source === "telegram" ||
        source.startsWith("telegram/") ||
        source === "buffer" ||
        source === "node:buffer"
      ) {
        return gramJsStubPath;
      }
      if (strippedWrapperHintRe.test(source)) {
        const resolved = await this.resolve(source, importer, {
          skipSelf: true,
        });
        if (!resolved) return null;
        if (resolved.id === bufferShimPath) return noopShimPath;
        if (strippedTelegramFiles.has(resolved.id)) return gramJsStubPath;
      }
      return null;
    },
  };
}

/**
 * Rewrites barrel imports from `@phosphor-icons/react` to direct CSR icon
 * module imports (`@phosphor-icons/react/dist/csr/<Icon>`).
 *
 * Without this, Vite's dev pre-bundler resolves the entire barrel (1,500+ CSR
 * icons PLUS `import * as ssr` = 3,000+ components) into a single 6.6 MB file
 * with an inline base64 sourcemap (>60 MB HTTP response), stalling WebKit/WKWebView
 * past the 10-second boot watchdog on startup.
 */
function phosphorDirectImports() {
  const importRe = /import\s+\{([^}]+)\}\s+from\s+["']@phosphor-icons\/react["'];?/g;
  return {
    name: "teledrive-phosphor-direct-imports",
    enforce: "pre" as const,
    transform(code: string, id: string) {
      if (!code.includes("@phosphor-icons/react") || id.includes("node_modules")) {
        return null;
      }
      let changed = false;
      const transformed = code.replace(importRe, (_match, specifiers: string) => {
        const directLines: string[] = [];
        const typeSpecs: string[] = [];
        for (const raw of specifiers.split(",")) {
          const part = raw.trim();
          if (!part) continue;
          if (part.startsWith("type ")) {
            typeSpecs.push(part.slice(5).trim());
            continue;
          }
          const m = part.match(/^([A-Za-z0-9_]+)(?:\s+as\s+([A-Za-z0-9_]+))?$/);
          if (!m) return _match;
          const orig = m[1];
          const local = m[2];
          directLines.push(
            local && local !== orig
              ? `import { ${orig} as ${local} } from "@phosphor-icons/react/dist/csr/${orig}";`
              : `import { ${orig} } from "@phosphor-icons/react/dist/csr/${orig}";`
          );
        }
        changed = true;
        if (typeSpecs.length > 0) {
          directLines.push(`import type { ${typeSpecs.join(", ")} } from "@phosphor-icons/react";`);
        }
        return directLines.join("\n");
      });
      return changed ? { code: transformed, map: null } : null;
    },
  };
}

// https://vite.dev/config/
export default defineConfig(async () => ({
  define: {
    __TAURI_GRAMJS_STRIPPED__: JSON.stringify(isTauriBuild),
  },
  plugins: [
    ...(isTauriBuild ? [stripGramJsForTauri()] : []),
    phosphorDirectImports(),
    react(),
    tailwindcss(),
    ...(isTauriBuild
      ? []
      : [
          // CRITICAL: protocolImports must be set for web builds so the
          // polyfill's Buffer class is a singleton across ALL chunks — GramJS's
          // internal `instanceof Buffer` check fails if two chunks instantiate
          // separate Buffer classes.
          nodePolyfills({
            include: ["buffer", "events", "stream", "util", "crypto", "path", "os", "process"],
            globals: {
              Buffer: true,
              global: true,
              process: true,
            },
            protocolImports: true,
          }),
        ]),
  ],
  resolve: {
    alias: isTauriBuild
      ? {
          "@": path.resolve(import.meta.dirname, "./src"),
        }
      : {
          "@": path.resolve(import.meta.dirname, "./src"),
          buffer: path.resolve(import.meta.dirname, "node_modules/buffer"),
          "node:buffer": path.resolve(import.meta.dirname, "node_modules/buffer"),
        },
  },

  build: {
      // Raise the warning threshold since telegram MTProto client is ~1.5MB
      chunkSizeWarningLimit: 2500,
    },

    optimizeDeps: {
      exclude: ["@phosphor-icons/react"],
      include: [
        "react",
        "react-dom",
        "react-dom/client",
        "react-router-dom",
        "zustand",
        "i18next",
        "react-i18next",
        "i18next-browser-languagedetector",
        "sonner",
        "radix-ui",
        "next-themes",
        ...(isTauriBuild ? [] : ["telegram", "buffer"]),
        "fflate",
        "dompurify",
        "highlight.js",
        "marked",
        "qrcode",
        "@tauri-apps/api/core",
        "@tauri-apps/api/app",
        "@tauri-apps/api/event",
        "@tauri-apps/plugin-opener",
        "@tauri-apps/plugin-dialog",
        "@tauri-apps/plugin-fs",
        // CodeMirror core + all language packs (statically imported — must be pre-bundled)
        "@codemirror/view",
        "@codemirror/state",
        "@codemirror/commands",
        "@codemirror/language",
        "@codemirror/search",
        "@codemirror/autocomplete",
        "@codemirror/theme-one-dark",
        "@codemirror/lang-python",
        "@codemirror/lang-javascript",
        "@codemirror/lang-html",
        "@codemirror/lang-css",
        "@codemirror/lang-json",
        "@codemirror/lang-xml",
        "@codemirror/lang-rust",
        "@codemirror/lang-go",
        "@codemirror/lang-cpp",
        "@codemirror/lang-java",
        "@codemirror/lang-sql",
        "@codemirror/lang-markdown",
      ],
    },

    // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
    //
    // 1. prevent Vite from obscuring rust errors
    clearScreen: false,
    // 2. tauri expects a fixed port, fail if that port is not available
    server: {
      port: 1420,
      strictPort: true,
      host: host || "localhost",
      hmr: host
        ? {
          protocol: "ws",
          host,
          port: 1421,
        }
        : undefined,
      watch: {
        // 3. tell Vite to ignore watching `src-tauri`
        ignored: ["**/src-tauri/**"],
      },
    },
  }));
