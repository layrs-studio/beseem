// Starts the Rust server (dev mode) and the Vite dev server together.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";

const shell = process.platform === "win32";
const token = randomBytes(24).toString("base64url");
const env = { ...process.env, BESEEM_TOKEN: token };
const children = [
  spawn("cargo", ["run", "-p", "beseem-server", "--", "--dev"], { stdio: "inherit", shell, env }),
  spawn("pnpm", ["--filter", "@beseem/web", "dev"], { stdio: "inherit", shell, env }),
];
setTimeout(() => console.log(`\n  Beseem (dev): http://localhost:5173/?token=${token}\n`), 4000);
const stop = () => children.forEach((c) => c.kill());
process.on("SIGINT", stop);
process.on("SIGTERM", stop);
for (const child of children) child.on("exit", (code) => { stop(); process.exitCode = code ?? 0; });
