import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";
import { randomBytes, timingSafeEqual } from "node:crypto";
import type { IncomingMessage, ServerResponse } from "node:http";
import { BESEEM_MCP_SERVER, type AgentTool } from "../providers/types.ts";

interface Grant {
  token: string;
  tools: AgentTool[];
}

/**
 * Beseem's MCP endpoint for agents (stateless streamable HTTP). Each AI turn gets
 * its own bearer token bound to that turn's tools; revoked when the turn ends.
 * This is the seed of the per-workspace gateway (connections will plug in here).
 */
export class McpGateway {
  private readonly grants = new Map<string, Grant>();

  issue(tools: AgentTool[]): string {
    const token = randomBytes(32).toString("base64url");
    this.grants.set(token, { token, tools });
    return token;
  }

  revoke(token: string): void {
    this.grants.delete(token);
  }

  private authorize(req: IncomingMessage): Grant | null {
    const header = req.headers.authorization ?? "";
    const match = /^Bearer\s+(.+)$/i.exec(header);
    if (!match) return null;
    const presented = Buffer.from(match[1]!);
    for (const grant of this.grants.values()) {
      const expected = Buffer.from(grant.token);
      if (expected.length === presented.length && timingSafeEqual(expected, presented)) return grant;
    }
    return null;
  }

  async handle(req: IncomingMessage, res: ServerResponse, body: unknown): Promise<void> {
    const grant = this.authorize(req);
    if (!grant) {
      res.writeHead(401, { "content-type": "application/json" }).end('{"error":"unauthorized"}');
      return;
    }
    const server = new McpServer({ name: BESEEM_MCP_SERVER, version: "0.0.0" });
    for (const t of grant.tools) {
      server.registerTool(t.name, { description: t.description, inputSchema: t.input }, async (args) => {
        const result = await t.handler(args as Record<string, unknown>);
        return { content: [{ type: "text" as const, text: result.text }], isError: result.isError ?? false };
      });
    }
    const transport = new StreamableHTTPServerTransport({ sessionIdGenerator: undefined });
    res.on("close", () => {
      void transport.close();
      void server.close();
    });
    await server.connect(transport);
    await transport.handleRequest(req, res, body);
  }
}
