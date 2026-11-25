import { useSyncExternalStore } from "react";

export type Route = { name: "new" } | { name: "view"; viewId: string } | { name: "memory" } | { name: "catalog" } | { name: "logins" } | { name: "home" };

function parse(hash: string): Route {
  const view = /^#\/v\/([^/]+)$/.exec(hash);
  if (view) return { name: "view", viewId: decodeURIComponent(view[1]!) };
  if (hash === "#/new") return { name: "new" };
  if (hash === "#/memory") return { name: "memory" };
  if (hash === "#/catalog") return { name: "catalog" };
  if (hash === "#/logins") return { name: "logins" };
  return { name: "home" };
}

let current = parse(location.hash);
const listeners = new Set<() => void>();
window.addEventListener("hashchange", () => {
  current = parse(location.hash);
  listeners.forEach((l) => l());
});

export function navigate(route: Route): void {
  location.hash =
    route.name === "view"
      ? `#/v/${encodeURIComponent(route.viewId)}`
      : route.name === "new"
        ? "#/new"
        : route.name === "memory"
          ? "#/memory"
          : route.name === "catalog"
            ? "#/catalog"
            : route.name === "logins"
              ? "#/logins"
              : "";
}

export function useRoute(): Route {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => current,
  );
}
