// Starts the Rust server (dev mode) and the Vite dev server together.
import { spawn } from "node:child_process";

const shell = process.platform === "win32";
const children = [
  spawn("cargo", ["run", "-p", "beseem-server", "--", "--dev"], { stdio: "inherit", shell }),
  spawn("pnpm", ["--filter", "@beseem/web", "dev"], { stdio: "inherit", shell }),
];
const stop = () => children.forEach((c) => c.kill());
process.on("SIGINT", stop);
process.on("SIGTERM", stop);
for (const child of children) child.on("exit", (code) => { stop(); process.exitCode = code ?? 0; });
