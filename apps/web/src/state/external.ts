import { store } from "./store.ts";

/** The desktop window marks itself (see apps/desktop): there, the page cannot open tabs. */
export const isDesktop = () => Boolean((window as { __BESEEM_DESKTOP__?: boolean }).__BESEEM_DESKTOP__);

/**
 * A tab opened during the click itself, before an await: browsers block a tab opened
 * later. Null in the desktop window or when the browser refused it.
 */
export function reserveTab(): Window | null {
  return isDesktop() ? null : window.open("", "_blank");
}

/**
 * Opens a page where the user is. In a browser that is a new tab: the server may run on
 * another machine, and the browser it would open is there. In the desktop window the
 * server opens the system browser.
 */
export async function openExternal(url: string, tab: Window | null = null): Promise<void> {
  if (!isDesktop()) {
    const opened = tab ?? window.open(url, "_blank");
    if (opened) {
      opened.opener = null;
      if (tab) opened.location.href = url;
      return;
    }
  }
  await store.rpc.call("system.openExternal", { url });
}
