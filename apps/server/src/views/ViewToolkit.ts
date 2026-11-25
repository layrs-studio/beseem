import { PromptDock, type Item, type View } from "@beseem/contracts";
import { z } from "zod";
import { runLane } from "../orchestrator/decide.ts";
import type { Orchestrator } from "../orchestrator/Orchestrator.ts";
import type { AgentTool, AgentToolResult } from "../providers/types.ts";

const MAX_HTML_BYTES = 2_000_000;
const MAX_STORE_VALUE_BYTES = 1_000_000;

class ToolError extends Error {}

/**
 * The tools an AI turn uses to build and change its view. Every write is checked
 * against the run: a run that is no longer running cannot change the view.
 */
export function createViewToolkit(orchestrator: Orchestrator, runId: string): AgentTool[] {
  const store = orchestrator.store;

  const context = () => {
    const run = store.getRun(runId);
    if (!run || run.status !== "running") throw new ToolError("This run is no longer active.");
    const view = store.getView(run.viewId);
    if (!view || view.archivedAt) throw new ToolError("The view no longer exists.");
    return { run, view };
  };

  const currentHtml = (view: View): string =>
    view.currentVersion > 0 ? (store.getVersion(view.id, view.currentVersion)?.html ?? "") : "";

  const commitVersion = async (html: string, summary: string): Promise<number> => {
    if (Buffer.byteLength(html, "utf8") > MAX_HTML_BYTES) {
      throw new ToolError(`The canvas is too large (max ${MAX_HTML_BYTES} bytes).`);
    }
    let created = 0;
    const { view: initial } = context();
    await orchestrator.write(runLane(initial.id), () => {
      const { run, view } = context();
      const now = new Date().toISOString();
      const version = view.latestVersion + 1;
      created = version;
      const body = {
        viewId: view.id,
        version,
        html,
        summary,
        author: "ai" as const,
        runId: run.id,
        createdAt: now,
      };
      const { html: _html, ...info } = body;
      const item: Item = {
        id: `${run.id}:v${version}`,
        viewId: view.id,
        runId: run.id,
        kind: "view_change",
        text: summary,
        toolName: null,
        toolStatus: null,
        version,
        streaming: false,
        createdAt: now,
        updatedAt: now,
      };
      return {
        writes: () => store.insertVersionBody(body),
        events: [
          { type: "view.version.added", version: info },
          {
            type: "view.upserted",
            view: { ...view, currentVersion: version, latestVersion: version, updatedAt: now },
          },
          { type: "item.upserted", item },
        ],
      };
    });
    return created;
  };

  const updateView = async (patch: (view: View) => Partial<View>) => {
    const { view: initial } = context();
    await orchestrator.write(runLane(initial.id), () => {
      const { view } = context();
      return {
        events: [
          {
            type: "view.upserted",
            view: { ...view, ...patch(view), updatedAt: new Date().toISOString() },
          },
        ],
      };
    });
  };

  const safe =
    (fn: (args: Record<string, unknown>) => Promise<string>) =>
    async (args: Record<string, unknown>): Promise<AgentToolResult> => {
      try {
        return { text: await fn(args) };
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        return { text: `Error: ${message}`, isError: true };
      }
    };

  return [
    {
      name: "view_read",
      description:
        "Read the current view: title, the user's original need, current version number, prompt box position, the canvas HTML and the keys saved in the view's store.",
      input: {},
      handler: safe(async () => {
        const { view } = context();
        return JSON.stringify(
          {
            title: view.title,
            need: view.need,
            currentVersion: view.currentVersion,
            promptDock: view.layout.promptDock,
            storeKeys: store.listStore(view.id).map((e) => e.key),
            html: currentHtml(view),
          },
          null,
          2,
        );
      }),
    },
    {
      name: "view_write",
      description:
        "Replace the whole canvas with a new self-contained HTML document. Creates a new version of the view that the user can undo. Prefer view_edit for small changes.",
      input: {
        html: z.string().describe("Complete HTML document (inline CSS and JS, no external resources)."),
        summary: z
          .string()
          .describe("One short sentence, in the user's language, describing what changed."),
      },
      handler: safe(async (args) => {
        const version = await commitVersion(String(args.html), String(args.summary).slice(0, 300));
        return `Saved as version ${version}.`;
      }),
    },
    {
      name: "view_edit",
      description:
        "Apply exact string replacements to the current canvas HTML. Each old_string must appear exactly once. Creates a new version of the view.",
      input: {
        edits: z
          .array(z.object({ old_string: z.string(), new_string: z.string() }))
          .min(1)
          .describe("Replacements applied in order."),
        summary: z
          .string()
          .describe("One short sentence, in the user's language, describing what changed."),
      },
      handler: safe(async (args) => {
        const { view } = context();
        let html = currentHtml(view);
        if (!html) throw new ToolError("The view is empty: use view_write first.");
        const edits = z
          .array(z.object({ old_string: z.string(), new_string: z.string() }))
          .parse(args.edits);
        for (const [i, edit] of edits.entries()) {
          const first = html.indexOf(edit.old_string);
          if (edit.old_string === "" || first === -1) {
            throw new ToolError(`Edit ${i + 1}: old_string not found. Read the view again.`);
          }
          if (html.indexOf(edit.old_string, first + 1) !== -1) {
            throw new ToolError(`Edit ${i + 1}: old_string appears more than once; add context.`);
          }
          html = html.slice(0, first) + edit.new_string + html.slice(first + edit.old_string.length);
        }
        const version = await commitVersion(html, String(args.summary).slice(0, 300));
        return `Saved as version ${version}.`;
      }),
    },
    {
      name: "view_set_title",
      description: "Rename the view (short, in the user's language, max 60 characters).",
      input: { title: z.string().min(1).max(60) },
      handler: safe(async (args) => {
        const title = String(args.title).trim().slice(0, 60);
        await updateView(() => ({ title }));
        return `Title set to "${title}".`;
      }),
    },
    {
      name: "view_set_layout",
      description:
        "Choose where the prompt box sits for this view: 'bottom' (floating, default), 'right' (side panel, good for tables and reviews), 'top' (thin bar, frees vertical space for grids), 'collapsed' (small button).",
      input: { prompt_dock: PromptDock },
      handler: safe(async (args) => {
        const promptDock = PromptDock.parse(args.prompt_dock);
        await updateView((view) => ({ layout: { ...view.layout, promptDock } }));
        return `Prompt box set to ${promptDock}.`;
      }),
    },
    {
      name: "store_list",
      description: "List the values saved in this view's store (the view's own data).",
      input: {},
      handler: safe(async () => {
        const { view } = context();
        return JSON.stringify(store.listStore(view.id), null, 2);
      }),
    },
    {
      name: "store_set",
      description:
        "Save a JSON value in this view's store under a key. The canvas reads it with beseem.store.get(key) and is notified of the change.",
      input: {
        key: z.string().min(1).max(200),
        value: z.any().describe("Any JSON value. null deletes the key."),
      },
      handler: safe(async (args) => {
        const key = String(args.key);
        const value = args.value ?? null;
        if (Buffer.byteLength(JSON.stringify(value), "utf8") > MAX_STORE_VALUE_BYTES) {
          throw new ToolError("Value too large.");
        }
        const { view: initial } = context();
        await orchestrator.write(runLane(initial.id), () => {
          const { view } = context();
          const now = new Date().toISOString();
          return {
            writes: () =>
              value === null
                ? store.deleteStoreValue(view.id, key)
                : store.writeStoreValue(view.id, key, value, now),
            events: [{ type: "view.store.changed", viewId: view.id, key }],
          };
        });
        return value === null ? `Deleted "${key}".` : `Saved "${key}".`;
      }),
    },
  ];
}
