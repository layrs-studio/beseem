// Checks that every message key the Rust server can send exists in the web app's
// English catalog (the other catalogs are checked against it by the compiler).
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";

const root = new URL("..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");

function rustFiles(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === "target" || name === "tests" ? [] : rustFiles(path);
    return name.endsWith(".rs") ? [path] : [];
  });
}

const catalog = readFileSync(join(root, "apps/web/src/i18n/en.ts"), "utf8");
const known = new Set([...catalog.matchAll(/^\s*"([\w.]+)":/gm)].map((m) => m[1]));

const patterns = [
  [/Message::new\("([\w.]+)"\)/g, (k) => k],
  [/Message::new\(if [^{]+\{ "([\w.]+)" \} else \{ "([\w.]+)" \}\)/g, null],
  [/\breject\("(\w+)"\)/g, (k) => `rejection.${k}`],
  [/\breject_as\("\w+", "([\w.]+)"\)/g, (k) => k],
  [/Rejection::new\("(\w+)"\)/g, (k) => `rejection.${k}`],
  // Any literal that looks like a catalog key (helpers such as invalid("rejection.…")).
  [/"(rejection\.[a-z_]+)"/g, (k) => k],
  [/^\s*name: "(\w+)",/gm, (k) => `tool.${k}`, "tools.rs"],
];

const missing = new Set();
let found = 0;
for (const file of rustFiles(join(root, "crates"))) {
  // Unit tests use made-up keys.
  const source = readFileSync(file, "utf8").split("#[cfg(test)]")[0];
  for (const [pattern, toKey, only] of patterns) {
    if (only && !file.endsWith(only)) continue;
    for (const match of source.matchAll(pattern)) {
      const keys = toKey ? [toKey(match[1])] : match.slice(1);
      for (const key of keys) {
        found += 1;
        if (!known.has(key)) missing.add(`${key}  (${file.slice(root.length)})`);
      }
    }
  }
}

if (missing.size > 0) {
  console.error(`Message keys used by the server but missing from apps/web/src/i18n/en.ts:\n  ${[...missing].join("\n  ")}`);
  process.exit(1);
}
console.log(`i18n: ${found} server message keys, all in the catalog`);
