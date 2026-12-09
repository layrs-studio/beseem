import type { SVGProps } from "react";

/** Stroke icons drawn on a 24 px grid; they take the current text colour. */
const PATHS = {
  plus: "M12 5v14M5 12h14",
  arrowUp: "M12 19V5M5 12l7-7 7 7",
  arrowRight: "M5 12h14M13 5l7 7-7 7",
  check: "M20 6 9 17l-5-5",
  x: "M18 6 6 18M6 6l12 12",
  chevronDown: "m6 9 6 6 6-6",
  chevronRight: "m9 6 6 6-6 6",
  pencil: "M12 20h9M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z",
  trash: "M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6M10 11v6M14 11v6",
  cpu: "M7 7h10v10H7ZM10 10h4v4h-4ZM10 2v3M14 2v3M10 19v3M14 19v3M2 10h3M2 14h3M19 10h3M19 14h3",
  panes: "M4 4h7v16H4ZM13 4h7v7h-7ZM13 13h7v7h-7Z",
  lock: "M6 11h12v10H6ZM8 11V7a4 4 0 0 1 8 0v4M12 15v2",
  download: "M12 3v12M7 10l5 5 5-5M4 20h16",
  upload: "M12 21V9M7 14l5-5 5 5M4 4h16",
  sliders: "M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6",
  history: "M3 12a9 9 0 1 0 3-6.7L3 8M3 3v5h5M12 7v5l3 2",
  undo: "M9 14 4 9l5-5M4 9h11a5 5 0 0 1 0 10h-3",
  clock: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18ZM12 7v5l3 2",
  sparkle: "M12 3l1.9 5.6L19.5 10.5l-5.6 1.9L12 18l-1.9-5.6L4.5 10.5l5.6-1.9ZM19 3v4M17 5h4",
  memory: "M6 8.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5ZM18 8.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5ZM12 20.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5ZM8.5 6h7M7.3 8.2l3.5 7.6M16.7 8.2l-3.5 7.6",
  users: "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM22 21v-2a4 4 0 0 0-3-3.9M16 3.1a4 4 0 0 1 0 7.8",
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z",
  layout: "M4 4h7v7H4ZM13 4h7v4h-7ZM13 10h7v10h-7ZM4 13h7v7H4Z",
  message: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2Z",
  play: "M7 4v16l13-8Z",
  stop: "M7 7h10v10H7Z",
  search: "M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16ZM21 21l-4.3-4.3",
  link: "M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7",
  copy: "M8 8h12v12H8ZM16 8V4H4v12h4",
  calendar: "M4 6h16v14H4ZM4 10h16M8 3v4M16 3v4",
  receipt: "M6 3h12v18l-3-2-3 2-3-2-3 2ZM9 8h6M9 12h6M9 16h3",
  mail: "M3 6h18v12H3ZM3 7l9 6 9-6",
  chat: "M8 10h8M8 14h5M21 12a9 9 0 0 1-13.5 7.8L3 21l1.2-4.5A9 9 0 1 1 21 12Z",
  inbox: "M22 12h-6l-2 3h-4l-2-3H2M5.5 5h13L22 12v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-6Z",
  question: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18ZM9.1 9a3 3 0 0 1 5.8 1c0 2-3 2.5-3 4.5M12 17.5h.01",
  bolt: "M13 2 4 14h7l-1 8 9-12h-7Z",
  key: "M15 7a4 4 0 1 1-3.9 4.9L3 20v-3h2v-2h2v-2l2.1-2.1A4 4 0 0 1 15 7ZM16 8h.01",
  globe: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18ZM3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18",
  logOut: "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9",
  refresh: "M21 12a9 9 0 0 1-15.5 6.3L3 16M3 12a9 9 0 0 1 15.5-6.3L21 8M21 3v5h-5M3 21v-5h5",
  book: "M4 19.5A2.5 2.5 0 0 1 6.5 17H20V3H6.5A2.5 2.5 0 0 0 4 5.5ZM4 19.5A2.5 2.5 0 0 0 6.5 22H20v-5",
  tag: "M3 12V4a1 1 0 0 1 1-1h8l9 9-9 9ZM8 8h.01",
  wifiOff: "M2 2l20 20M8.5 16.5a5 5 0 0 1 7 0M5 13a10 10 0 0 1 5.2-2.8M19 13a10 10 0 0 0-2.4-1.7M2 8.8a15 15 0 0 1 4.2-2.7M22 8.8A15 15 0 0 0 10.7 5M12 20h.01",
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name, size = 16, ...props }: { name: IconName; size?: number } & SVGProps<SVGSVGElement>) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.8}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className="icon"
      {...props}
    >
      <path d={PATHS[name]} />
    </svg>
  );
}

/** The Beseem mark: a B made of three panes, in the app's soft colours. They move on hover. */
export function Logo({ size = 28 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 32 32" aria-hidden="true" className="logo">
      <rect className="pane-a" x="2" y="3" width="13" height="26" rx="4" />
      <rect className="pane-b" x="17" y="3" width="13" height="12" rx="4" />
      <rect className="pane-c" x="17" y="17" width="13" height="12" rx="4" />
    </svg>
  );
}

/** The soft colours, in the order views receive them (a strong tone and a soft fill each). */
export const VIEW_COLORS = ["sage", "sky", "honey", "clay", "rose", "teal"] as const;

/** The colour of a view (or workspace), stable for its id. */
export function colorOf(id: string): (typeof VIEW_COLORS)[number] {
  let hash = 0;
  for (const c of id) hash = (hash * 31 + c.charCodeAt(0)) >>> 0;
  return VIEW_COLORS[hash % VIEW_COLORS.length]!;
}

/** A coloured initial for a view or a workspace. */
export function Avatar({ id, label, size = 22 }: { id: string; label: string; size?: number }) {
  const initial = label.trim().charAt(0).toUpperCase() || "·";
  return (
    <span
      className="avatar"
      style={{ width: size, height: size, ["--c" as string]: `var(--${colorOf(id)})`, ["--c-soft" as string]: `var(--${colorOf(id)}-soft)`, fontSize: size * 0.52 }}
    >
      {initial}
    </span>
  );
}

/** A title with one word highlighted by a marker stroke that draws itself. */
export function Marked({ text, mark }: { text: string; mark: string }) {
  const at = mark ? text.indexOf(mark) : -1;
  if (at < 0) return <>{text}</>;
  return (
    <>
      {text.slice(0, at)}
      <span className="mark">{mark}</span>
      {text.slice(at + mark.length)}
    </>
  );
}
