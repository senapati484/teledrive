import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const localesDir = path.join(root, "src/i18n/locales");

function flatten(obj: Record<string, unknown>, prefix = ""): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(obj)) {
    const nk = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === "object" && !Array.isArray(v)) {
      Object.assign(out, flatten(v as Record<string, unknown>, nk));
    } else {
      out[nk] = v;
    }
  }
  return out;
}

function placeholders(val: unknown): string[] {
  if (typeof val !== "string") return [];
  return [...new Set([...val.matchAll(/\{\{([^}]+)\}\}/g)].map((m) => m[1].trim()))].sort();
}

describe("i18n interpolation placeholder parity", () => {
  it("keeps {{...}} variable names identical to English across all locales", () => {
    const locales = fs
      .readdirSync(localesDir)
      .filter((d) => fs.statSync(path.join(localesDir, d)).isDirectory())
      .sort();
    const enFiles = fs
      .readdirSync(path.join(localesDir, "en"))
      .filter((f) => f.endsWith(".json"))
      .sort();

    const mismatches: string[] = [];
    for (const file of enFiles) {
      const en = flatten(JSON.parse(fs.readFileSync(path.join(localesDir, "en", file), "utf8")));
      for (const locale of locales) {
        if (locale === "en") continue;
        const targetPath = path.join(localesDir, locale, file);
        if (!fs.existsSync(targetPath)) continue;
        const cur = flatten(JSON.parse(fs.readFileSync(targetPath, "utf8")));
        for (const [key, value] of Object.entries(cur)) {
          const enKey =
            en[key] !== undefined ? key : key.replace(/_(zero|two|few|many)$/, "_other");
          if (en[enKey] === undefined) continue;
          const expected = placeholders(en[enKey]);
          const actual = placeholders(value);
          if (JSON.stringify(expected) === JSON.stringify(actual)) continue;
          // Arabic CLDR zero/singular/dual phrases intentionally replace numeric
          // tokens with grammatical forms (e.g. "ملفان", "صف واحد من صف واحد").
          const arOmittedOk = new Set(["count", "count, number", "shown", "skipped"]);
          if (
            locale === "ar" &&
            /_(zero|one|two)$/.test(key) &&
            actual.every((p) => expected.includes(p)) &&
            expected.every((p) => actual.includes(p) || arOmittedOk.has(p))
          ) {
            continue;
          }
          mismatches.push(
            `${locale}/${file}:${key} expected=${JSON.stringify(expected)} actual=${JSON.stringify(actual)}`
          );
        }
      }
    }
    expect(mismatches).toEqual([]);
  });
});
