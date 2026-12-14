import { Fragment, createElement } from "react";
import { rosterKey } from "../../roster.cjs";
import english from "../../../locales/en.json" with { type: "json" };
import events from "../../../locales/events.json" with { type: "json" };
import languages from "./languages.json" with { type: "json" };

export { languages };

let current = { code: "en", locale: "en", ...english };
const formatters = new Map();

function formatter(Type, options) {
  const key = Type.name + JSON.stringify(options);
  let instance = formatters.get(key);
  if (!instance) {
    instance = new Type(current.locale, options);
    formatters.set(key, instance);
  }
  return instance;
}

export function systemLanguage(preferred = []) {
  const browser = globalThis.navigator;
  const fallback = browser?.languages?.length ? browser.languages : [browser?.language];
  for (const tag of preferred?.length ? preferred : fallback) {
    if (!tag) continue;
    try {
      const [locale] = Intl.getCanonicalLocales(String(tag).replaceAll("_", "-"));
      const base = locale.split("-")[0];
      const code = base === "pt" ? "pt-BR" : base;
      if (Object.hasOwn(languages, code)) return { code, locale };
    } catch {
      continue;
    }
  }
  return { code: "en", locale: "en" };
}

export async function loadLanguage(preference, system, read) {
  const selected = Object.hasOwn(languages, preference);
  const code = selected ? preference : system.code;
  const locale = code === system.code ? system.locale : code;
  const catalog = JSON.parse(await read(code));
  return { code, locale, ...catalog };
}

export function applyLanguage(catalog) {
  const locale = new Intl.Locale(catalog.locale);
  const week = locale.getWeekInfo?.() ?? locale.weekInfo;
  current = { ...catalog, weekStart: (week?.firstDay ?? 1) % 7 };
  formatters.clear();
  if (globalThis.document) document.documentElement.lang = current.code;
}

export function language() {
  return current.code;
}

export function weekStart() {
  return current.weekStart ?? 1;
}

export const msg = text => text;

function lookup(key, count) {
  const { messages, runtime } = current;
  if (Object.hasOwn(runtime, key)) return runtime[key];
  const entry = Object.hasOwn(messages, key) ? messages[key] : english.messages[key];
  if (typeof entry === "string") return entry;
  if (!entry || typeof entry !== "object") return key.split("@@")[0];
  const form = formatter(Intl.PluralRules).select(count);
  return entry[form] ?? entry.other;
}

const adbReport = "ADB reports {addr} as {state}.";
const patterns = events.templates.map(key => {
  const [prefix, field, suffix] = key.split(/\{(\w+)\}/);
  return { key, prefix, field, suffix };
});

export function runtimeText(value) {
  if (!value || typeof value !== "string") return value;
  if (Object.hasOwn(events.aliases, value)) return t(events.aliases[value]);
  if (Object.hasOwn(current.runtime, value)) return current.runtime[value];
  if (Object.hasOwn(current.messages, value) && typeof current.messages[value] === "string") return current.messages[value];
  const adb = /^ADB reports (.+) as (.+)\.$/.exec(value);
  if (adb) return t(adbReport, { addr: adb[1], state: adb[2] });
  for (const { key, prefix, field, suffix } of patterns) {
    if (!value.startsWith(prefix) || !value.endsWith(suffix)) continue;
    const raw = value.slice(prefix.length, value.length - suffix.length);
    if (!raw) continue;
    let text = raw;
    if (field === "brawler") text = brawlerName(raw);
    if (field === "reason" && (Object.hasOwn(current.runtime, raw) || Object.hasOwn(current.messages, raw))) text = t(raw);
    return t(key, { [field]: text });
  }
  return value;
}

const precise = { maximumFractionDigits: 12 };

function placeholder(vars, name, fallback) {
  if (!vars || !Object.hasOwn(vars, name)) return fallback;
  const value = vars[name];
  return typeof value === "number" ? formatNumber(value, Number.isInteger(value) ? undefined : precise) : value ?? "";
}

export function t(key, vars) {
  const text = lookup(key, vars?.count);
  return vars ? text.replace(/\{(\w+)\}/g, (part, name) => placeholder(vars, name, part)) : text;
}

export function tx(key, vars) {
  return lookup(key, vars.count)
    .split(/(\{\w+\})/)
    .map((part, index) => createElement(Fragment, { key: index },
      index % 2 ? placeholder(vars, part.slice(1, -1), part) : part));
}

export function formatNumber(number, options) {
  return formatter(Intl.NumberFormat, options).format(number);
}

export function dateFormat(options) {
  return formatter(Intl.DateTimeFormat, options);
}

export function formatList(items, type = "conjunction") {
  return formatter(Intl.ListFormat, { type }).format(items);
}

export function formatDuration(units) {
  if (Intl.DurationFormat) return formatter(Intl.DurationFormat, { style: "narrow" }).format(units);
  return Object.entries(units)
    .filter(([, value]) => value)
    .map(([unit, value]) => formatNumber(value, {
      style: "unit", unit: unit.slice(0, -1), unitDisplay: "narrow",
    }))
    .join(" ");
}

export function compare(a, b) {
  return formatter(Intl.Collator).compare(a, b);
}

export function brawlerName(name) {
  if (!name || current.code === "en") return name;
  const key = rosterKey(name);
  return Object.hasOwn(current.brawlers, key) ? current.brawlers[key] : name;
}
