import type { Account } from "@beseem/contracts";

/** Variables that would leak another session's identity or credentials into a provider process. */
const STRIPPED_PREFIXES = ["CLAUDE_CODE_", "CLAUDE_AGENT_SDK_", "ANTHROPIC_", "OPENAI_", "CODEX_"];
const STRIPPED_EXACT = new Set(["CLAUDECODE", "ELECTRON_RUN_AS_NODE", "CLAUDE_CONFIG_DIR"]);
/** Needed by Claude Code on Windows; kept. */
const KEPT = new Set(["CLAUDE_CODE_GIT_BASH_PATH"]);

/**
 * Environment for a provider process bound to one account. Accounts are isolated
 * by their config home (CLAUDE_CONFIG_DIR / CODEX_HOME), never by changing HOME
 * (that would hide the macOS keychain).
 */
export function providerEnv(account: Account, base: NodeJS.ProcessEnv = process.env): Record<string, string> {
  const env: Record<string, string> = {};
  for (const [key, value] of Object.entries(base)) {
    if (value === undefined) continue;
    const upper = key.toUpperCase();
    if (!KEPT.has(upper)) {
      if (STRIPPED_EXACT.has(upper)) continue;
      if (STRIPPED_PREFIXES.some((p) => upper.startsWith(p))) continue;
    }
    env[key] = value;
  }
  if (account.homePath) {
    if (account.provider === "claude") env.CLAUDE_CONFIG_DIR = account.homePath;
    else env.CODEX_HOME = account.homePath;
  }
  return env;
}
