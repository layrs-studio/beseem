import { afterEach, describe, expect, it } from "vitest";
import type { ProviderAdapter, ProviderEvent, TurnInput } from "../providers/types.ts";
import { createHarness, type Harness } from "../testing/harness.ts";

/** Provider whose turn runs a scripted list of tool calls. */
function scripted(calls: { name: string; args: Record<string, unknown> }[], results: string[]): ProviderAdapter {
  return {
    kind: "claude",
    models: () => [],
    async *runTurn(input: TurnInput): AsyncIterable<ProviderEvent> {
      for (const call of calls) {
        const tool = input.tools.find((t) => t.name === call.name)!;
        const result = await tool.handler(call.args);
        results.push(`${result.isError ? "ERR" : "OK"} ${result.text}`);
      }
      yield { type: "completed" };
    },
  };
}

let h: Harness;
afterEach(async () => {
  await h?.close();
  h = undefined as unknown as Harness;
});

describe("view tools", () => {
  it("edits the canvas with exact replacements and versions each change", async () => {
    const results: string[] = [];
    h = await createHarness({
      adapters: {
        claude: scripted(
          [
            { name: "view_write", args: { html: "<h1>Congés</h1><p>A</p><p>A</p>", summary: "v1" } },
            { name: "view_edit", args: { edits: [{ old_string: "Congés", new_string: "Absences" }], summary: "renomme" } },
            { name: "view_edit", args: { edits: [{ old_string: "<p>A</p>", new_string: "x" }], summary: "ambigu" } },
            { name: "view_edit", args: { edits: [{ old_string: "absent", new_string: "x" }], summary: "absent" } },
            { name: "view_set_title", args: { title: "Absences de l'équipe" } },
            { name: "view_set_layout", args: { prompt_dock: "right" } },
            { name: "view_read", args: {} },
          ],
          results,
        ),
      },
    });
    const { workspaceId } = await h.setupWorkspace();
    await h.dispatch({ type: "view.create", viewId: "v1", runId: "r1", workspaceId, need: "Congés" });
    await h.app.worker.drain();

    expect(results[0]).toBe("OK Saved as version 1.");
    expect(results[1]).toBe("OK Saved as version 2.");
    expect(results[2]).toMatch(/^ERR .*more than once/);
    expect(results[3]).toMatch(/^ERR .*not found/);
    expect(JSON.parse(results[6]!.slice(3))).toMatchObject({
      title: "Absences de l'équipe",
      currentVersion: 2,
      promptDock: "right",
      html: "<h1>Absences</h1><p>A</p><p>A</p>",
    });
    expect(h.app.store.getView("v1")).toMatchObject({ latestVersion: 2, layout: { promptDock: "right" } });
  });

  it("refuses writes once the run is over", async () => {
    let captured: TurnInput | null = null;
    h = await createHarness({
      adapters: {
        claude: {
          kind: "claude",
          models: () => [],
          async *runTurn(input) {
            captured = input;
            yield { type: "completed" };
          },
        },
      },
    });
    const { workspaceId } = await h.setupWorkspace();
    await h.dispatch({ type: "view.create", viewId: "v1", runId: "r1", workspaceId, need: "Test" });
    await h.app.worker.drain();
    const write = captured!.tools.find((t) => t.name === "view_write")!;
    const late = await write.handler({ html: "<p>trop tard</p>", summary: "late" });
    expect(late.isError).toBe(true);
    expect(h.app.store.getView("v1")?.latestVersion).toBe(0);
  });
});
