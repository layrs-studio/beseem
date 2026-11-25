import { Codex, type ThreadEvent, type ThreadItem } from "@openai/codex-sdk";
import type { Account, ModelOption } from "@beseem/contracts";
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import {
  BESEEM_MCP_SERVER,
  type ProviderAdapter,
  type ProviderEvent,
  type TurnInput,
} from "../types.ts";

const DEFAULT_MODEL: ModelOption = { id: "", label: "Par défaut", hint: "le modèle recommandé par OpenAI" };

/** Models come from the account's own Codex cache (`models_cache.json`), never hard-coded. */
function cachedModels(account: Account): ModelOption[] {
  const home = account.homePath ?? process.env.CODEX_HOME ?? join(homedir(), ".codex");
  try {
    const cache = JSON.parse(readFileSync(join(home, "models_cache.json"), "utf8")) as {
      models?: { slug?: string; display_name?: string; description?: string; visibility?: string }[];
    };
    return (cache.models ?? [])
      .filter((m) => m.slug && (m.visibility ?? "list") === "list")
      .map((m) => ({ id: m.slug!, label: m.display_name ?? m.slug!, hint: m.description ?? "" }));
  } catch {
    return [];
  }
}

/**
 * Drives Codex through the Codex SDK (`codex exec`), logged in with the user's own
 * account (CODEX_HOME in `env`). Beseem's tools are reached over the per-turn HTTP
 * MCP endpoint; the sandbox is read-only, without network, and approvals are off.
 */
export class CodexAdapter implements ProviderAdapter {
  readonly kind = "codex" as const;

  models(account: Account): ModelOption[] {
    return [DEFAULT_MODEL, ...cachedModels(account)];
  }

  async *runTurn(input: TurnInput): AsyncIterable<ProviderEvent> {
    const codex = new Codex({
      ...(input.executablePath ? { codexPathOverride: input.executablePath } : {}),
      env: input.env,
      config: {
        developer_instructions: input.systemPrompt,
        mcp_servers: {
          [BESEEM_MCP_SERVER]: {
            url: input.mcp.url,
            http_headers: { Authorization: `Bearer ${input.mcp.token}` },
            tool_timeout_sec: 120,
            // Approvals are off for the turn, so unapproved MCP calls would be denied.
            // Beseem's tools only touch this view (and are scoped by the token): pre-approve them.
            default_tools_approval_mode: "approve",
          },
        },
      },
    });
    const threadOptions = {
      ...(input.model ? { model: input.model } : {}),
      workingDirectory: input.workingDirectory,
      skipGitRepoCheck: true,
      sandboxMode: "read-only" as const,
      approvalPolicy: "never" as const,
      networkAccessEnabled: false,
      webSearchMode: "disabled" as const,
    };
    const thread = input.resumeSessionId
      ? codex.resumeThread(input.resumeSessionId, threadOptions)
      : codex.startThread(threadOptions);

    let failed = false;
    try {
      const { events } = await thread.runStreamed(input.prompt, { signal: input.signal });
      for await (const event of events as AsyncGenerator<ThreadEvent>) {
        switch (event.type) {
          case "thread.started":
            yield { type: "session", sessionId: event.thread_id };
            break;
          case "item.started":
          case "item.updated":
          case "item.completed": {
            const mapped = mapItem(event.item, event.type === "item.completed");
            if (mapped) yield mapped;
            break;
          }
          case "turn.completed":
            yield { type: "completed" };
            break;
          case "turn.failed":
            failed = true;
            yield { type: "failed", message: friendlyCodexError(event.error.message) };
            break;
          case "error":
            failed = true;
            yield { type: "failed", message: friendlyCodexError(event.message) };
            break;
          default:
            break;
        }
      }
    } catch (error) {
      if (input.signal.aborted || failed) return;
      const message = error instanceof Error ? error.message : String(error);
      yield { type: "failed", message: friendlyCodexError(message) };
    }
  }
}

function mapItem(item: ThreadItem, done: boolean): ProviderEvent | null {
  switch (item.type) {
    case "agent_message":
      return { type: "text", key: item.id, text: item.text, done };
    case "mcp_tool_call":
      return {
        type: "tool",
        key: item.id,
        name: item.tool,
        status: item.status === "in_progress" ? "running" : item.status,
        ...(item.error ? { detail: item.error.message } : {}),
      };
    case "error":
      // Non-fatal notices (a fatal error ends the turn with turn.failed): log, don't show.
      if (done) console.warn(`[codex] ${item.message}`);
      return null;
    default:
      return null;
  }
}

export function friendlyCodexError(raw: string): string {
  const text = raw.toLowerCase();
  if (text.includes("login") || text.includes("401") || text.includes("unauthorized")) {
    return "Ce compte ChatGPT n'est pas connecté. Reconnectez-le dans les réglages des comptes.";
  }
  if (text.includes("usage limit") || text.includes("rate limit") || text.includes("429")) {
    return "La limite d'utilisation de ce compte ChatGPT est atteinte. Réessayez plus tard.";
  }
  return `ChatGPT a rencontré une erreur : ${raw}`;
}
