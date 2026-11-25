import type { Account, ModelOption, ProviderKind } from "@beseem/contracts";
import type { z } from "zod";

/** A tool the AI can call during a turn (exposed over MCP). Defined once, used by every provider. */
export interface AgentTool {
  name: string;
  description: string;
  /** Zod raw shape of the input object. */
  input: z.ZodRawShape;
  handler(args: Record<string, unknown>): Promise<AgentToolResult>;
}

export interface AgentToolResult {
  text: string;
  isError?: boolean;
}

/** Name of the MCP server exposing Beseem's tools to agents. */
export const BESEEM_MCP_SERVER = "beseem";

/** Per-turn HTTP MCP endpoint (used by providers that cannot host in-process tools). */
export interface McpEndpoint {
  url: string;
  token: string;
}

export interface TurnInput {
  account: Account;
  /** Resolved provider executable. */
  executablePath: string | null;
  /** Provider model id; empty = provider default. */
  model: string;
  systemPrompt: string;
  prompt: string;
  /** Provider conversation to continue, if any. */
  resumeSessionId: string | null;
  tools: AgentTool[];
  mcp: McpEndpoint;
  /** Empty working directory dedicated to the view. */
  workingDirectory: string;
  /** Environment for the provider process (account home, cleaned variables). */
  env: Record<string, string>;
  signal: AbortSignal;
}

/** Normalized stream of a provider turn. */
export type ProviderEvent =
  | { type: "session"; sessionId: string }
  | { type: "text"; key: string; text: string; done: boolean }
  | { type: "tool"; key: string; name: string; status: "running" | "completed" | "failed"; detail?: string }
  | { type: "completed" }
  | { type: "failed"; message: string };

export interface ProviderAdapter {
  readonly kind: ProviderKind;
  runTurn(input: TurnInput): AsyncIterable<ProviderEvent>;
  models(account: Account): ModelOption[];
}
