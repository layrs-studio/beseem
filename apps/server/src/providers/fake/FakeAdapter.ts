import type { ModelOption, ProviderKind } from "@beseem/contracts";
import type { ProviderAdapter, ProviderEvent, TurnInput } from "../types.ts";

/**
 * Deterministic provider for tests and for running Beseem without an AI account
 * (BESEEM_FAKE_PROVIDER=1). Prompt keywords drive its behaviour:
 * - "[slow]": waits until interrupted
 * - "[fail]": the turn fails
 * Otherwise it writes a small canvas echoing the prompt and saves it in the store.
 */
export class FakeAdapter implements ProviderAdapter {
  constructor(readonly kind: ProviderKind) {}

  models(): ModelOption[] {
    return [{ id: "", label: "Démo", hint: "réponses simulées" }];
  }

  async *runTurn(input: TurnInput): AsyncIterable<ProviderEvent> {
    const sessionId = input.resumeSessionId ?? `fake-session-${Math.random().toString(36).slice(2)}`;
    yield { type: "session", sessionId };
    yield { type: "text", key: "t1", text: "Je m'en occupe", done: false };

    if (input.prompt.includes("[slow]")) {
      await new Promise<void>((resolve) => {
        if (input.signal.aborted) return resolve();
        input.signal.addEventListener("abort", () => resolve(), { once: true });
      });
      return;
    }
    if (input.prompt.includes("[fail]")) {
      yield { type: "failed", message: "Échec simulé." };
      return;
    }

    const call = async (name: string, args: Record<string, unknown>) => {
      const t = input.tools.find((x) => x.name === name);
      if (!t) throw new Error(`missing tool ${name}`);
      return t.handler(args);
    };

    yield { type: "tool", key: "c1", name: "store_set", status: "running" };
    await call("store_set", { key: "dernier_message", value: input.prompt });
    yield { type: "tool", key: "c1", name: "store_set", status: "completed" };

    yield { type: "tool", key: "c2", name: "view_write", status: "running" };
    const escaped = input.prompt.replace(/[&<>]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;" })[c]!);
    const written = await call("view_write", {
      html: `<!doctype html><html><head><meta charset="utf-8"><title>Démo</title></head><body style="font-family:system-ui;padding:24px"><h1>Vue de démonstration</h1><p id="need">${escaped}</p><p id="saved"></p><script>beseem.store.get("dernier_message").then(v => document.getElementById("saved").textContent = "Enregistré : " + v);</script></body></html>`,
      summary: "Première version de la vue",
    });
    yield {
      type: "tool",
      key: "c2",
      name: "view_write",
      status: written.isError ? "failed" : "completed",
    };
    yield { type: "text", key: "t1", text: "Je m'en occupe. La vue est prête.", done: true };
    yield { type: "completed" };
  }
}
