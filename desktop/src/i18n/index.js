import { Fragment, createElement } from "react";
import en from "./en.js";
import fr from "./fr.js";
import es from "./es.js";
import ptBR from "./pt-BR.js";
import ru from "./ru.js";
import brawlerNames from "./brawler-names.js";

// English text is the key. Plural entries are objects keyed by Intl.PluralRules
// category ({ one, few, many, other }); "@@context" disambiguates identical text.
const dictionaries = { en, fr, es, "pt-BR": ptBR, ru };

export const languageNames = [
  ["en", "English"],
  ["fr", "Français"],
  ["es", "Español"],
  ["pt-BR", "Português (Brasil)"],
  ["ru", "Русский"],
];

let current = "en";
const cache = new Map();

function cached(kind, options, make) {
  const id = kind + current + JSON.stringify(options ?? {});
  let value = cache.get(id);
  if (!value) cache.set(id, (value = make()));
  return value;
}

export function detectLanguage(preferred = globalThis.navigator?.languages ?? []) {
  for (const tag of preferred) {
    const lower = String(tag).toLowerCase();
    if (lower.startsWith("pt")) return "pt-BR";
    const base = lower.split("-")[0];
    if (base !== "pt" && Object.hasOwn(dictionaries, base)) return base;
  }
  return "en";
}

export function resolveLanguage(preference) {
  return preference && Object.hasOwn(dictionaries, preference) ? preference : detectLanguage();
}

export function setLanguage(preference) {
  current = resolveLanguage(preference);
  if (globalThis.document) document.documentElement.lang = current;
  return current;
}

export function language() {
  return current;
}

// Marks text for the translation checker without translating it yet.
export const msg = text => text;

function lookup(text, count) {
  let entry = dictionaries[current][text];
  let rules = current;
  if (entry == null || entry === "") {
    entry = en[text];
    rules = "en";
  }
  if (entry == null) entry = text.replace(/@@[^@]*$/, "");
  if (typeof entry === "object") {
    const category = cached("plural", rules, () => new Intl.PluralRules(rules)).select(count ?? 0);
    entry = entry[category] ?? entry.other;
  }
  return entry;
}

function value(vars, name) {
  const item = vars?.[name];
  return name === "count" && typeof item === "number" ? formatNumber(item) : item;
}

export function t(text, vars) {
  return lookup(text, vars?.count).replace(/\{(\w+)\}/g, (match, name) =>
    vars && name in vars ? String(value(vars, name) ?? "") : match);
}

// Like t, but placeholders may be React elements.
export function tx(text, vars) {
  return lookup(text, vars?.count)
    .split(/(\{\w+\})/)
    .filter(Boolean)
    .map((part, index) => {
      const name = /^\{(\w+)\}$/.exec(part)?.[1];
      const content = name && vars && name in vars ? value(vars, name) : part;
      return createElement(Fragment, { key: index }, content);
    });
}

export function formatNumber(number, options) {
  return cached("number", options, () => new Intl.NumberFormat(current, options)).format(number);
}

export function dateFormat(options) {
  return cached("date", options, () => new Intl.DateTimeFormat(current, options));
}

export function formatList(items, type = "conjunction") {
  return cached("list", type, () => new Intl.ListFormat(current, { type })).format(items);
}

export function compare(a, b) {
  return cached("collator", null, () => new Intl.Collator(current)).compare(a, b);
}

const brawlerKey = name => name.normalize("NFKD").toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

// Brawler names stay English in profiles and history; only the display changes.
export function brawlerName(name) {
  if (!name) return name;
  return brawlerNames[current]?.[brawlerKey(name)] ?? name;
}
