/** Checks the runtime manager against the real npm registry (downloads into a temp dir). */
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { RuntimeManager } from "../src/providers/runtimes/RuntimeManager.ts";

const dataDir = mkdtempSync(join(tmpdir(), "beseem-runtime-"));
const rm = new RuntimeManager({ dataDir });
let last = -10;
rm.onProgress((p) => {
  if (p.phase !== "downloading" || p.percent === null || p.percent >= last + 25) {
    if (p.percent !== null) last = p.percent;
    console.log(`  ${p.provider} ${p.phase}${p.percent !== null ? ` ${p.percent}%` : ""}`);
  }
});
try {
  for (const provider of ["claude", "codex"] as const) console.log(`${provider} latest:`, await rm.latestRelease(provider));
  const install = process.argv[2] as "claude" | "codex" | undefined;
  if (install) {
    const started = Date.now();
    const active = await rm.ensure(install);
    console.log(`${install} installed ${active.release} (cli ${active.cliVersion}) in ${Math.round((Date.now() - started) / 1000)}s`);
    console.log(`  path inside data dir: ${active.path.startsWith(dataDir)}`);
  }
} finally {
  rmSync(dataDir, { recursive: true, force: true });
}
