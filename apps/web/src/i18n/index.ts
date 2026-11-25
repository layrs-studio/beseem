import type { Message } from "@beseem/contracts";
import { en } from "./en.ts";
import { fr } from "./fr.ts";

export type Key = keyof typeof en;
export type Locale = "en" | "fr";
type Params = Record<string, string | number>;

const catalogs: Record<Locale, Record<Key, string>> = { en, fr };

export const LOCALES: { id: Locale; label: string }[] = [
  { id: "en", label: "English" },
  { id: "fr", label: "Français" },
];

const LOCALE_KEY = "beseem.locale";

function detectLocale(): Locale {
  try {
    const saved = localStorage.getItem(LOCALE_KEY);
    if (saved === "en" || saved === "fr") return saved;
  } catch {
    // storage unavailable: follow the browser
  }
  for (const tag of navigator.languages ?? [navigator.language]) {
    const base = tag.toLowerCase().split("-")[0];
    if (base === "en" || base === "fr") return base;
  }
  return "en";
}

/** Language of the interface, fixed for the page's lifetime. */
export const locale: Locale = detectLocale();
document.documentElement.lang = locale;
const catalog = catalogs[locale];

/** Saves the choice and reloads the page in the new language. */
export function setLocale(next: Locale): void {
  try {
    localStorage.setItem(LOCALE_KEY, next);
  } catch {
    // not remembered; still applied below for this load
  }
  location.reload();
}

const fill = (text: string, params?: Params) =>
  params ? text.replace(/\{(\w+)\}/g, (match, name: string) => (name in params ? String(params[name]) : match)) : text;

export function t(key: Key, params?: Params): string {
  return fill(catalog[key], params);
}

type PluralBase = { [K in Key]: K extends `${infer Base}.one` ? Base : never }[Key];
const pluralRules = new Intl.PluralRules(locale);

/** Plural form of `<base>.one` / `<base>.other`, with `{count}` filled. */
export function tn(base: PluralBase, count: number, params?: Params): string {
  const form = pluralRules.select(count) === "one" ? "one" : "other";
  return t(`${base}.${form}` as Key, { count, ...params });
}

export function isKey(key: string): key is Key {
  return Object.prototype.hasOwnProperty.call(en, key);
}

/** Translates a message sent by the server. */
export function tm(message: Message | null | undefined): string {
  if (!message) return "";
  if (message.key === "raw") return message.params.text ?? "";
  if (isKey(message.key)) return t(message.key, message.params);
  // A key this build does not know (newer server): show what can be shown.
  return message.params.detail ?? message.key;
}

export const dateTimeFormat = new Intl.DateTimeFormat(locale, { dateStyle: "short", timeStyle: "short" });
