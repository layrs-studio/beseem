import { createSdkMcpServer, query, tool, type SDKMessage } from "@anthropic-ai/claude-agent-sdk";
import type { ModelOption } from "@beseem/contracts";
import {
  BESEEM_MCP_SERVER,
  type ProviderAdapter,
  type ProviderEvent,
  type TurnInput,
} from "../types.ts";

const MODELS: ModelOption[] = [
  { id: "", label: "Par défaut", hint: "le modèle recommandé par Claude" },
  { id: "opus", label: "Claude Opus", hint: "le plus capable" },
  { id: "sonnet", label: "Claude Sonnet", hint: "équilibré" },
  { id: "haiku", label: "Claude Haiku", hint: "rapide, économe" },
];

type StreamEvent = {
  type: string;
  index?: number;
  message?: { id?: string };
  content_block?: { type: string; id?: string; name?: string };
  delta?: { type: string; text?: string };
};

/**
 * Drives Claude Code through the Claude Agent SDK, logged in with the user's own
 * account (CLAUDE_CONFIG_DIR in `env`). Beseem's tools run in-process over an
 * SDK MCP server; every built-in tool (files, shell, web) is disabled.
 */
export class ClaudeAdapter implements ProviderAdapter {
  readonly kind = "claude" as const;

  models(): ModelOption[] {
    return MODELS;
  }

  async *runTurn(input: TurnInput): AsyncIterable<ProviderEvent> {
    const server = createSdkMcpServer({
      name: BESEEM_MCP_SERVER,
      version: "0.0.0",
      alwaysLoad: true,
      tools: input.tools.map((t) =>
        tool(t.name, t.description, t.input, async (args) => {
          const result = await t.handler(args as Record<string, unknown>);
          return { content: [{ type: "text", text: result.text }], isError: result.isError ?? false };
        }),
      ),
    });

    const abortController = new AbortController();
    const onAbort = () => abortController.abort();
    input.signal.addEventListener("abort", onAbort, { once: true });

    const stream = query({
      prompt: input.prompt,
      options: {
        abortController,
        cwd: input.workingDirectory,
        env: { ...input.env, CLAUDE_AGENT_SDK_CLIENT_APP: "beseem/0.0.0" },
        ...(input.executablePath ? { pathToClaudeCodeExecutable: input.executablePath } : {}),
        ...(input.model ? { model: input.model } : {}),
        ...(input.resumeSessionId ? { resume: input.resumeSessionId } : {}),
        // As T3 Code does: keep Claude Code's own system prompt and append ours.
        systemPrompt: { type: "preset", preset: "claude_code", append: input.systemPrompt },
        mcpServers: { [BESEEM_MCP_SERVER]: server },
        tools: [],
        allowedTools: input.tools.map((t) => `mcp__${BESEEM_MCP_SERVER}__${t.name}`),
        permissionMode: "dontAsk",
        settingSources: [],
        includePartialMessages: true,
      },
    });

    let messageId = "msg";
    const texts = new Map<number, { key: string; text: string }>();
    const toolNames = new Map<string, string>();
    let sawResult = false;

    try {
      for await (const message of stream as AsyncIterable<SDKMessage>) {
        switch (message.type) {
          case "system":
            if (message.subtype === "init") yield { type: "session", sessionId: message.session_id };
            break;
          case "stream_event": {
            if (message.parent_tool_use_id) break;
            const event = message.event as StreamEvent;
            if (event.type === "message_start" && event.message?.id) {
              messageId = event.message.id;
              texts.clear();
            } else if (event.type === "content_block_start" && event.content_block?.type === "text") {
              texts.set(event.index ?? 0, { key: `${messageId}:${event.index ?? 0}`, text: "" });
            } else if (event.type === "content_block_delta" && event.delta?.type === "text_delta") {
              const entry = texts.get(event.index ?? 0);
              if (entry) {
                entry.text += event.delta.text ?? "";
                yield { type: "text", key: entry.key, text: entry.text, done: false };
              }
            } else if (event.type === "content_block_stop") {
              const entry = texts.get(event.index ?? 0);
              if (entry) {
                texts.delete(event.index ?? 0);
                yield { type: "text", key: entry.key, text: entry.text, done: true };
              }
            }
            break;
          }
          case "assistant": {
            if (message.parent_tool_use_id) break;
            for (const block of message.message.content) {
              if (block.type === "tool_use") {
                const name = stripMcpPrefix(block.name);
                toolNames.set(block.id, name);
                yield { type: "tool", key: block.id, name, status: "running" };
              }
            }
            break;
          }
          case "user": {
            if (message.parent_tool_use_id) break;
            const content = message.message.content;
            if (!Array.isArray(content)) break;
            for (const block of content) {
              if (typeof block === "object" && block && block.type === "tool_result") {
                const name = toolNames.get(block.tool_use_id) ?? "tool";
                yield {
                  type: "tool",
                  key: block.tool_use_id,
                  name,
                  status: block.is_error ? "failed" : "completed",
                };
              }
            }
            break;
          }
          case "result":
            sawResult = true;
            if (message.subtype === "success" && !message.is_error) {
              yield { type: "completed" };
            } else {
              const detail =
                message.subtype === "success"
                  ? message.result
                  : "errors" in message && Array.isArray(message.errors)
                    ? message.errors.join("; ")
                    : message.subtype;
              yield { type: "failed", message: friendlyClaudeError(String(detail || message.subtype)) };
            }
            break;
          default:
            break;
        }
      }
      if (!sawResult && !input.signal.aborted) {
        yield { type: "failed", message: "Claude s'est arrêté sans réponse." };
      }
    } catch (error) {
      if (input.signal.aborted) return;
      const message = error instanceof Error ? error.message : String(error);
      yield { type: "failed", message: friendlyClaudeError(message) };
    } finally {
      input.signal.removeEventListener("abort", onAbort);
    }
  }
}

function stripMcpPrefix(name: string): string {
  const prefix = `mcp__${BESEEM_MCP_SERVER}__`;
  return name.startsWith(prefix) ? name.slice(prefix.length) : name;
}

export function friendlyClaudeError(raw: string): string {
  const text = raw.toLowerCase();
  if (text.includes("login") || text.includes("authenticat") || text.includes("401")) {
    return "Ce compte Claude n'est pas connecté. Reconnectez-le dans les réglages des comptes.";
  }
  if (text.includes("usage limit") || text.includes("rate limit") || text.includes("429")) {
    return "La limite d'utilisation de ce compte Claude est atteinte. Réessayez plus tard ou changez de modèle.";
  }
  return `Claude a rencontré une erreur : ${raw}`;
}
