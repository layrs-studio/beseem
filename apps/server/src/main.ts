import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { App } from "./App.ts";
import { RpcServer } from "./server/RpcServer.ts";

function defaultDataDir(): string {
  if (process.env.BESEEM_HOME) return resolve(process.env.BESEEM_HOME);
  if (process.platform === "win32") {
    return join(process.env.APPDATA ?? join(homedir(), "AppData", "Roaming"), "Beseem");
  }
  if (process.platform === "darwin") return join(homedir(), "Library", "Application Support", "Beseem");
  return join(process.env.XDG_DATA_HOME ?? join(homedir(), ".local", "share"), "beseem");
}

const here = dirname(fileURLToPath(import.meta.url));
const dataDir = defaultDataDir();
const port = Number(process.env.BESEEM_PORT ?? 4317);
const fakeProviders = process.env.BESEEM_FAKE_PROVIDER === "1";
const devMode = process.argv.includes("--dev");

const app = new App({ dataDir, fakeProviders });
const server = new RpcServer(app, {
  host: "127.0.0.1",
  port,
  webDir: process.env.BESEEM_WEB_DIR ?? resolve(here, "../../web/dist"),
  // The Vite dev server's origin is trusted only in dev mode: in production any other
  // local app on that port could otherwise drive Beseem.
  allowedOrigins: devMode
    ? (process.env.BESEEM_DEV_ORIGINS ?? "http://localhost:5173,http://127.0.0.1:5173").split(",").filter(Boolean)
    : [],
});

await server.listen();
app.setBaseUrl(() => server.url);
await app.start();
console.log(`[beseem] ${server.url} (data: ${dataDir}${fakeProviders ? ", fake providers" : ""})`);

let stopping = false;
const shutdown = async () => {
  if (stopping) return;
  stopping = true;
  await server.close();
  await app.stop();
  process.exit(0);
};
process.on("SIGINT", () => void shutdown());
process.on("SIGTERM", () => void shutdown());
