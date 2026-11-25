import type { ProviderKind } from "@beseem/contracts";
import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";

const require = createRequire(import.meta.url);
const isWindows = process.platform === "win32";

export interface ResolvedExecutable {
  /** Absolute path to the native binary. */
  path: string;
  version: string;
  /**
   * `system`: found on the PC · `managed`: downloaded by Beseem into its data folder ·
   * `bundled`: the SDK's own npm copy (development). Never installed globally.
   */
  source: "system" | "managed" | "bundled";
}

export function run(
  file: string,
  args: string[],
  options: { env?: NodeJS.ProcessEnv; timeoutMs?: number; input?: string } = {},
): Promise<{ code: number; stdout: string; stderr: string }> {
  return new Promise((resolve) => {
    const child = execFile(
      file,
      args,
      { env: options.env ?? process.env, timeout: options.timeoutMs ?? 15_000, windowsHide: true },
      (error, stdout, stderr) => {
        const code =
          error && typeof (error as NodeJS.ErrnoException).code === "number"
            ? ((error as unknown as { code: number }).code)
            : error
              ? 1
              : 0;
        resolve({ code, stdout: String(stdout), stderr: String(stderr) });
      },
    );
    if (options.input !== undefined) child.stdin?.end(options.input);
  });
}

async function findOnPath(name: string): Promise<string[]> {
  const result = await run(isWindows ? "where" : "which", isWindows ? [name] : ["-a", name]);
  if (result.code !== 0) return [];
  return result.stdout
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
}

/** The SDKs cannot spawn Windows .cmd/.ps1 shims: only native binaries are accepted. */
const isNativeBinary = (path: string) => (isWindows ? /\.exe$/i.test(path) : true);

function bundledClaudePath(): string | null {
  try {
    const pkg = require.resolve(
      `@anthropic-ai/claude-agent-sdk-${process.platform}-${process.arch}/package.json`,
      { paths: [dirname(require.resolve("@anthropic-ai/claude-agent-sdk"))] },
    );
    const candidate = join(dirname(pkg), isWindows ? "claude.exe" : "claude");
    return existsSync(candidate) ? candidate : null;
  } catch {
    return null;
  }
}

const CODEX_TRIPLES: Record<string, string> = {
  "win32-x64": "x86_64-pc-windows-msvc",
  "win32-arm64": "aarch64-pc-windows-msvc",
  "darwin-x64": "x86_64-apple-darwin",
  "darwin-arm64": "aarch64-apple-darwin",
  "linux-x64": "x86_64-unknown-linux-musl",
  "linux-arm64": "aarch64-unknown-linux-musl",
};

function bundledCodexPath(): string | null {
  const key = `${process.platform}-${process.arch}`;
  const triple = CODEX_TRIPLES[key];
  if (!triple) return null;
  try {
    const sdkRequire = createRequire(require.resolve("@openai/codex-sdk"));
    const codexPkg = sdkRequire.resolve("@openai/codex/package.json");
    const platformPkg = createRequire(codexPkg).resolve(`@openai/codex-${key}/package.json`);
    const root = join(dirname(platformPkg), "vendor", triple);
    const binary = isWindows ? "codex.exe" : "codex";
    for (const candidate of [join(root, "bin", binary), join(root, "codex", binary)]) {
      if (existsSync(candidate)) return candidate;
    }
    return null;
  } catch {
    return null;
  }
}

const VERSION_RE = /(\d+)\.(\d+)\.(\d+)/;

function parseVersion(text: string): [number, number, number] | null {
  const m = VERSION_RE.exec(text);
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

function compareVersions(a: [number, number, number], b: [number, number, number]): number {
  for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i]! - b[i]!;
  return 0;
}

async function probe(path: string): Promise<string | null> {
  const result = await run(path, ["--version"], { timeoutMs: 10_000 });
  if (result.code !== 0) return null;
  const v = parseVersion(result.stdout);
  return v ? v.join(".") : null;
}

/** The CLI already on the PC, when it works and is recent enough for this build. */
export async function findSystemExecutable(
  provider: ProviderKind,
  minCliVersion: string,
): Promise<ResolvedExecutable | null> {
  const min = parseVersion(minCliVersion)!;
  for (const candidate of await findOnPath(provider)) {
    if (!isNativeBinary(candidate)) continue;
    const version = await probe(candidate);
    if (!version || compareVersions(parseVersion(version)!, min) < 0) continue;
    return { path: candidate, version, source: "system" };
  }
  return null;
}

/** The copy pulled in by the SDK's npm dependencies (development checkouts). */
export async function findDevExecutable(provider: ProviderKind): Promise<ResolvedExecutable | null> {
  const path = provider === "claude" ? bundledClaudePath() : bundledCodexPath();
  const version = path ? await probe(path) : null;
  return path && version ? { path, version, source: "bundled" } : null;
}
