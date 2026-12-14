import catalog from "../../assets/brawlers.json" with { type: "json" };
import { rosterKey } from "../roster.cjs";
import { brawlerName, compare } from "./i18n/index.js";

export const brawlers = catalog.map(item => ({ ...item, key: rosterKey(item.name) }));
export const brawlersByKey = new Map(brawlers.map(item => [item.key, item]));

export function canonicalBrawler(value) {
  const key = rosterKey(value);
  if (!key) return value;
  return brawlersByKey.get(key)?.name ??
    brawlers.find(item => rosterKey(brawlerName(item.name)) === key)?.name ?? value;
}

export function matchesBrawler(name, key) {
  return rosterKey(name).includes(key) || rosterKey(brawlerName(name)).includes(key);
}

export function historyNames({ name, view, sort }) {
  const query = rosterKey(name);
  const matches = query ? brawlers.filter(item => matchesBrawler(item.name, query)) : [];
  const order = view === "brawlers" && sort === "name"
    ? brawlers.map(item => item.name).sort((a, b) => compare(brawlerName(a), brawlerName(b)))
    : undefined;
  return {
    name_matches: matches.length ? matches.map(item => item.name) : undefined,
    name_order: order,
  };
}
