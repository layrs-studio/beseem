import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { RuntimeManager, type RuntimeSpec } from "./RuntimeManager.ts";

const REGISTRY = "https://registry.test";
const tar = process.platform === "win32" ? join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe") : "tar";
const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

function tempDir(prefix: string): string {
  const d = mkdtempSync(join(tmpdir(), prefix));
  dirs.push(d);
  return d;
}

/** Builds a package tarball containing package/cli.bin printing `version`. */
function makeTarball(version: string): Buffer {
  const root = tempDir("beseem-pkg-");
  mkdirSync(join(root, "package"));
  writeFileSync(join(root, "package", "cli.bin"), `version ${version}`);
  const file = join(root, "pkg.tgz");
  execFileSync(tar, ["-czf", file, "-C", root, "package"]);
  return readFileSync(file);
}

const spec: RuntimeSpec = {
  provider: "claude",
  packageName: "@fake/cli",
  packageVersion: (r) => r,
  accepts: (r) => r.startsWith("1."),
  binaryCandidates: [join("package", "cli.bin")],
  minCliVersion: "1.0.0",
};

function fakeRegistry(published: Record<string, Buffer>, options: { latest: string; corrupt?: string }) {
  const requests: string[] = [];
  const fetchImpl = (async (input: string | URL) => {
    const url = String(input);
    requests.push(url);
    if (url === `${REGISTRY}/@fake%2Fcli`) {
      return Response.json({
        "dist-tags": { latest: options.latest },
        versions: Object.fromEntries(Object.keys(published).map((v) => [v, {}])),
      });
    }
    const meta = /\/@fake%2Fcli\/([^/]+)$/.exec(url);
    if (meta) {
      const version = decodeURIComponent(meta[1]!);
      const body = published[version]!;
      const digest = createHash("sha512").update(options.corrupt === version ? Buffer.from("x") : body).digest("base64");
      return Response.json({ dist: { tarball: `${REGISTRY}/@fake/cli/-/cli-${version}.tgz`, integrity: `sha512-${digest}` } });
    }
    const tgz = /cli-([^/]+)\.tgz$/.exec(url);
    if (tgz) {
      const body = published[tgz[1]!]!;
      return new Response(new Uint8Array(body), { headers: { "content-length": String(body.length) } });
    }
    return new Response("not found", { status: 404 });
  }) as typeof fetch;
  return { fetchImpl, requests };
}

const probe = async (binary: string) => /version (\S+)/.exec(readFileSync(binary, "utf8"))?.[1] ?? null;

describe("RuntimeManager", () => {
  it("downloads, verifies and activates the newest accepted release", async () => {
    const dataDir = tempDir("beseem-rt-");
    const { fetchImpl } = fakeRegistry({ "1.0.0": makeTarball("1.0.0"), "2.0.0": makeTarball("2.0.0") }, { latest: "2.0.0" });
    const rm = new RuntimeManager({ dataDir, registry: REGISTRY, fetch: fetchImpl, probe, specs: { claude: spec } });
    const phases: string[] = [];
    rm.onProgress((p) => phases.push(p.phase));

    const active = await rm.ensure("claude");
    expect(active).toMatchObject({ release: "1.0.0", cliVersion: "1.0.0" }); // 2.0.0 is not accepted
    expect(existsSync(active.path)).toBe(true);
    expect(rm.active("claude")?.release).toBe("1.0.0");
    expect(phases).toContain("downloading");
    expect(phases.at(-1)).toBe("done");
    // Already installed: no new download.
    expect((await rm.ensure("claude")).installedAt).toBe(active.installedAt);
  });

  it("updates to a newer release and keeps the previous one", async () => {
    const dataDir = tempDir("beseem-rt-");
    const published: Record<string, Buffer> = { "1.0.0": makeTarball("1.0.0") };
    const registry = { latest: "1.0.0" };
    const { fetchImpl } = fakeRegistry(published, registry);
    const rm = new RuntimeManager({ dataDir, registry: REGISTRY, fetch: fetchImpl, probe, specs: { claude: spec } });
    await rm.ensure("claude");
    expect(await rm.update("claude")).toBeNull();

    published["1.1.0"] = makeTarball("1.1.0");
    registry.latest = "1.1.0";
    const updated = await rm.update("claude");
    expect(updated?.release).toBe("1.1.0");
    expect(rm.active("claude")?.cliVersion).toBe("1.1.0");
    expect(existsSync(join(dataDir, "runtimes", "claude", "1.0.0"))).toBe(true);
  });

  it("refuses a download whose integrity does not match, and keeps the active runtime", async () => {
    const dataDir = tempDir("beseem-rt-");
    const published: Record<string, Buffer> = { "1.0.0": makeTarball("1.0.0") };
    const registry: { latest: string; corrupt?: string } = { latest: "1.0.0" };
    const { fetchImpl } = fakeRegistry(published, registry);
    const rm = new RuntimeManager({ dataDir, registry: REGISTRY, fetch: fetchImpl, probe, specs: { claude: spec } });
    await rm.ensure("claude");

    published["1.2.0"] = makeTarball("1.2.0");
    registry.latest = "1.2.0";
    registry.corrupt = "1.2.0";
    await expect(rm.update("claude")).rejects.toThrow(/corrompu/);
    expect(rm.active("claude")?.release).toBe("1.0.0");
    expect(existsSync(join(dataDir, "runtimes", "claude", "1.2.0"))).toBe(false);
  });
});
