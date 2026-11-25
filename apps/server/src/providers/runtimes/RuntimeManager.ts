import type { ProviderKind, RuntimeProgress } from "@beseem/contracts";
import { createHash, randomBytes } from "node:crypto";
import { createWriteStream, existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { run } from "../executables.ts";

/**
 * Downloads, verifies and updates the provider CLIs inside Beseem's data directory
 * (never globally). Binaries come from the official npm packages that the Claude
 * Agent SDK and the Codex SDK themselves use; each tarball is checked against the
 * registry's sha512 integrity before being unpacked.
 *
 *   <dataDir>/runtimes/<provider>/<version>/package/...   one folder per version
 *   <dataDir>/runtimes/<provider>/active.json             pointer, swapped atomically
 */

export interface RuntimeSpec {
  provider: ProviderKind;
  /** npm package holding the native binary for this platform. */
  packageName: string;
  /** npm version of the platform package for a release version. */
  packageVersion(release: string): string;
  /** Release versions acceptable for this build of Beseem. */
  accepts(release: string): boolean;
  /** Paths (relative to the unpacked tarball) where the binary may be. */
  binaryCandidates: string[];
  /** Oldest CLI (`--version`) Beseem accepts from the PC. */
  minCliVersion: string;
}

export interface ActiveRuntime {
  provider: ProviderKind;
  release: string;
  path: string;
  cliVersion: string;
  integrity: string;
  installedAt: string;
}

export type ProgressListener = (progress: RuntimeProgress) => void;

export interface RuntimeManagerOptions {
  dataDir: string;
  registry?: string;
  fetch?: typeof fetch;
  /** Returns the CLI version printed by `<binary> --version`, or null. */
  probe?: (binary: string) => Promise<string | null>;
  specs?: Partial<Record<ProviderKind, RuntimeSpec>>;
  /** Download size cap (bytes). */
  maxDownloadBytes?: number;
}

const isWindows = process.platform === "win32";
const exe = (name: string) => (isWindows ? `${name}.exe` : name);
const platformKey = `${process.platform}-${process.arch}`;

const CODEX_TRIPLES: Record<string, string> = {
  "win32-x64": "x86_64-pc-windows-msvc",
  "win32-arm64": "aarch64-pc-windows-msvc",
  "darwin-x64": "x86_64-apple-darwin",
  "darwin-arm64": "aarch64-apple-darwin",
  "linux-x64": "x86_64-unknown-linux-musl",
  "linux-arm64": "aarch64-unknown-linux-musl",
};

type Version = [number, number, number];

export function parseRelease(text: string): Version | null {
  const m = /^(\d+)\.(\d+)\.(\d+)$/.exec(text.trim());
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

export function compareVersions(a: Version, b: Version): number {
  for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i]! - b[i]!;
  return 0;
}

export function cliVersionOf(output: string): string | null {
  const m = /(\d+\.\d+\.\d+)/.exec(output);
  return m ? m[1]! : null;
}

/**
 * Versions this build of Beseem was written against. Raise them when upgrading the
 * SDKs in package.json: newer CLIs are accepted, older ones are not.
 */
export const DEFAULT_SPECS: Record<ProviderKind, RuntimeSpec> = {
  claude: {
    provider: "claude",
    packageName: `@anthropic-ai/claude-agent-sdk-${platformKey}`,
    packageVersion: (release) => release,
    // Same 0.3.x line as the Agent SDK in package.json, at least its version.
    accepts: (release) => {
      const v = parseRelease(release);
      return !!v && v[0] === 0 && v[1] === 3 && v[2] >= 332;
    },
    binaryCandidates: [join("package", exe("claude"))],
    minCliVersion: "2.1.332",
  },
  codex: {
    provider: "codex",
    packageName: "@openai/codex",
    packageVersion: (release) => `${release}-${platformKey}`,
    accepts: (release) => {
      const v = parseRelease(release);
      return !!v && v[0] === 0 && v[1] >= 172;
    },
    binaryCandidates: CODEX_TRIPLES[platformKey]
      ? [
          join("package", "vendor", CODEX_TRIPLES[platformKey]!, "bin", exe("codex")),
          join("package", "vendor", CODEX_TRIPLES[platformKey]!, "codex", exe("codex")),
        ]
      : [],
    minCliVersion: "0.172.0",
  },
};

async function defaultProbe(binary: string): Promise<string | null> {
  const result = await run(binary, ["--version"], { timeoutMs: 15_000 });
  return result.code === 0 ? cliVersionOf(result.stdout) : null;
}

export class RuntimeManager {
  private readonly specs: Record<ProviderKind, RuntimeSpec>;
  private readonly fetchImpl: typeof fetch;
  private readonly probe: (binary: string) => Promise<string | null>;
  private readonly registry: string;
  private readonly locks = new Map<ProviderKind, Promise<unknown>>();
  private readonly listeners = new Set<ProgressListener>();

  constructor(private readonly options: RuntimeManagerOptions) {
    this.specs = { ...DEFAULT_SPECS, ...options.specs };
    this.fetchImpl = options.fetch ?? fetch;
    this.probe = options.probe ?? defaultProbe;
    this.registry = (options.registry ?? "https://registry.npmjs.org").replace(/\/$/, "");
  }

  spec(provider: ProviderKind): RuntimeSpec {
    return this.specs[provider];
  }

  onProgress(listener: ProgressListener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private emit(provider: ProviderKind, phase: RuntimeProgress["phase"], percent: number | null): void {
    this.listeners.forEach((l) => l({ provider, phase, percent }));
  }

  private dir(provider: ProviderKind): string {
    return join(this.options.dataDir, "runtimes", provider);
  }

  /** Serializes installs per provider. */
  private exclusive<T>(provider: ProviderKind, fn: () => Promise<T>): Promise<T> {
    const previous = this.locks.get(provider) ?? Promise.resolve();
    const next = previous.catch(() => undefined).then(fn);
    this.locks.set(provider, next);
    return next;
  }

  /** The installed runtime in use, if its binary is still there. */
  active(provider: ProviderKind): ActiveRuntime | null {
    try {
      const pointer = JSON.parse(readFileSync(join(this.dir(provider), "active.json"), "utf8")) as ActiveRuntime;
      return existsSync(pointer.path) ? pointer : null;
    } catch {
      return null;
    }
  }

  /** Newest release this build accepts, according to the registry. */
  async latestRelease(provider: ProviderKind): Promise<string | null> {
    const spec = this.specs[provider];
    // Abbreviated packument: only what installers need (the full one is huge for @openai/codex).
    const doc = (await this.getJson(
      `${this.registry}/${encodeName(spec.packageName)}`,
      "application/vnd.npm.install-v1+json",
    )) as {
      "dist-tags"?: Record<string, string>;
      versions?: Record<string, unknown>;
    };
    const published = new Set(Object.keys(doc.versions ?? {}));
    const release = doc["dist-tags"]?.latest;
    if (release && spec.accepts(release) && published.has(spec.packageVersion(release))) return release;
    // Fallback: highest accepted, non-prerelease release that has a package for this platform.
    const releases = [...published]
      .map((v) => (spec.provider === "codex" ? v.replace(new RegExp(`-${platformKey}$`), "") : v))
      .filter((r) => parseRelease(r) && spec.accepts(r) && published.has(spec.packageVersion(r)));
    releases.sort((a, b) => compareVersions(parseRelease(b)!, parseRelease(a)!));
    return releases[0] ?? null;
  }

  /** Installs the newest accepted release unless it is already active. */
  ensure(provider: ProviderKind): Promise<ActiveRuntime> {
    return this.exclusive(provider, async () => {
      const current = this.active(provider);
      if (current) return current;
      const release = await this.latestRelease(provider);
      if (!release) throw new Error("Aucune version compatible n'est disponible au téléchargement.");
      return this.installRelease(provider, release);
    });
  }

  /** Installs a newer accepted release if there is one. Returns it, or null when up to date. */
  update(provider: ProviderKind): Promise<ActiveRuntime | null> {
    return this.exclusive(provider, async () => {
      const current = this.active(provider);
      const release = await this.latestRelease(provider);
      if (!release) return null;
      if (current && compareVersions(parseRelease(release)!, parseRelease(current.release)!) <= 0) return null;
      return this.installRelease(provider, release);
    });
  }

  private async installRelease(provider: ProviderKind, release: string): Promise<ActiveRuntime> {
    const spec = this.specs[provider];
    if (!spec.accepts(release)) throw new Error(`Version ${release} refusée.`);
    const base = this.dir(provider);
    mkdirSync(base, { recursive: true });
    const target = join(base, release);
    const staging = join(base, `.staging-${release}-${randomBytes(4).toString("hex")}`);
    const archive = `${staging}.tgz`;

    try {
      this.emit(provider, "metadata", null);
      const meta = (await this.getJson(
        `${this.registry}/${encodeName(spec.packageName)}/${encodeURIComponent(spec.packageVersion(release))}`,
      )) as { dist?: { tarball?: string; integrity?: string } };
      const tarball = meta.dist?.tarball;
      const integrity = meta.dist?.integrity;
      if (!tarball || !integrity?.startsWith("sha512-")) throw new Error("Métadonnées du paquet incomplètes.");
      if (!tarball.startsWith(`${this.registry}/`)) throw new Error("Origine du téléchargement inattendue.");

      await this.download(provider, tarball, archive, integrity);

      this.emit(provider, "unpacking", null);
      mkdirSync(staging, { recursive: true });
      // Windows' own bsdtar (not Git's MSYS tar, which misreads C:\ paths); it refuses ".." entries.
      const tar = isWindows ? join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe") : "tar";
      const untar = await run(tar, ["-xzf", archive, "-C", staging], { timeoutMs: 10 * 60_000 });
      if (untar.code !== 0) throw new Error(`Décompression impossible : ${untar.stderr.slice(0, 200)}`);

      const relBinary = spec.binaryCandidates.find((c) => existsSync(join(staging, c)));
      if (!relBinary) throw new Error("Binaire introuvable dans le paquet téléchargé.");
      const cliVersion = await this.probe(join(staging, relBinary));
      if (!cliVersion) throw new Error("Le binaire téléchargé ne démarre pas.");

      rmSync(target, { recursive: true, force: true });
      await renameWithRetry(staging, target);
      const pointer: ActiveRuntime = {
        provider,
        release,
        path: join(target, relBinary),
        cliVersion,
        integrity,
        installedAt: new Date().toISOString(),
      };
      const tmp = join(base, `.active-${randomBytes(4).toString("hex")}.json`);
      writeFileSync(tmp, JSON.stringify(pointer, null, 2));
      await renameWithRetry(tmp, join(base, "active.json"));
      this.emit(provider, "done", 100);
      this.prune(provider, release);
      return pointer;
    } catch (error) {
      this.emit(provider, "failed", null);
      throw error;
    } finally {
      rmSync(archive, { force: true });
      rmSync(staging, { recursive: true, force: true });
    }
  }

  private async download(provider: ProviderKind, url: string, file: string, integrity: string): Promise<void> {
    const response = await this.fetchImpl(url);
    if (!response.ok || !response.body) throw new Error(`Téléchargement refusé (${response.status}).`);
    const total = Number(response.headers.get("content-length")) || null;
    const max = this.options.maxDownloadBytes ?? 600 * 1024 * 1024;
    if (total && total > max) throw new Error("Téléchargement trop volumineux.");
    const hash = createHash("sha512");
    let received = 0;
    let lastPercent = -1;
    const meter = new TransformStream<Uint8Array, Uint8Array>({
      transform: (chunk, controller) => {
        received += chunk.byteLength;
        if (received > max) throw new Error("Téléchargement trop volumineux.");
        hash.update(chunk);
        const percent = total ? Math.floor((received / total) * 100) : null;
        if (percent !== null && percent !== lastPercent) {
          lastPercent = percent;
          this.emit(provider, "downloading", percent);
        }
        controller.enqueue(chunk);
      },
    });
    await pipeline(Readable.fromWeb(response.body.pipeThrough(meter) as never), createWriteStream(file));
    const actual = `sha512-${hash.digest("base64")}`;
    if (actual !== integrity) throw new Error("Le fichier téléchargé est corrompu (empreinte invalide).");
  }

  /** Keeps the active release and the previous one; older folders are removed when possible. */
  private prune(provider: ProviderKind, keep: string): void {
    const base = this.dir(provider);
    const releases = readdirSync(base)
      .filter((name) => parseRelease(name))
      .sort((a, b) => compareVersions(parseRelease(b)!, parseRelease(a)!));
    const kept = new Set([keep, releases.find((r) => r !== keep)]);
    for (const release of releases) {
      if (kept.has(release)) continue;
      try {
        rmSync(join(base, release), { recursive: true, force: true });
      } catch {
        // still in use (Windows locks running binaries): next prune
      }
    }
  }

  private async getJson(url: string, accept = "application/json"): Promise<unknown> {
    const response = await this.fetchImpl(url, { headers: { accept } });
    if (!response.ok) throw new Error(`Registre indisponible (${response.status}).`);
    return response.json();
  }
}

function encodeName(name: string): string {
  return name.startsWith("@") ? `@${encodeURIComponent(name.slice(1))}` : encodeURIComponent(name);
}

async function renameWithRetry(from: string, to: string): Promise<void> {
  // Antivirus scanners briefly lock freshly written executables on Windows.
  for (let attempt = 0; ; attempt++) {
    try {
      renameSync(from, to);
      return;
    } catch (error) {
      if (attempt >= 10) throw error;
      await new Promise((r) => setTimeout(r, 200 * (attempt + 1)));
    }
  }
}
