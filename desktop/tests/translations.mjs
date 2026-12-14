import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { brawlers, brawlersByKey, canonicalBrawler, historyNames } from "../src/brawler-catalog.js";
import {
  applyLanguage, brawlerName, formatNumber, language, languages, loadLanguage as load, systemLanguage, t, weekStart,
} from "../src/i18n/index.js";
import { languageOptions, matchesLanguage } from "../src/i18n/language-options.js";
import { queueProgress, sessionText } from "../src/i18n/session.js";

const system = systemLanguage(["en-US"]);
const loadLanguage = (code, preferred) => load(code, preferred,
  key => readFileSync(join(import.meta.dirname, "../../locales", key + ".json"), "utf8"));
const use = async code => applyLanguage(await loadLanguage(code, system));

function messageKeys() {
  const base = join(import.meta.dirname, "../../locales");
  const { aliases, templates } = JSON.parse(readFileSync(join(base, "events.json"), "utf8"));
  const { runtime } = JSON.parse(readFileSync(join(base, "en.json"), "utf8"));
  for (const key of templates) assert.match(key, /^[^{}]+\{\w+\}[^{}]*$/);
  const keys = new Set([...Object.values(aliases), ...templates].filter(key => !Object.hasOwn(runtime, key)));
  for (const dir of ["src", "ui"]) {
    const root = join(import.meta.dirname, "..", dir);
    for (const name of readdirSync(root, { recursive: true })) {
      if (!/\.[jt]sx?$/.test(name)) continue;
      const source = readFileSync(join(root, name), "utf8");
      for (const [, literal] of source.matchAll(/\b(?:t|tx|msg)\(\s*("(?:[^"\\]|\\.)*")/g)) {
        keys.add(JSON.parse(literal));
      }
    }
  }
  return keys;
}

test("all languages cover the same UI and keep all placeholders", async () => {
  const keys = messageKeys();
  const plurals = new Set([...keys].filter(key => key.includes("{count}")));
  const placeholders = text => [...text.matchAll(/\{\w+\}/g)].map(([key]) => key).sort();
  for (const code of Object.keys(languages)) {
    const { messages } = await loadLanguage(code, system);
    assert.deepEqual(new Set(Object.keys(messages)), code === "en" ? plurals : keys, code);
    for (const [key, translation] of Object.entries(messages)) {
      const label = code + ": " + key;
      if (typeof translation !== "string") {
        assert.ok(plurals.has(key) && translation.other, label);
        const rules = new Intl.PluralRules(code);
        for (const n of [0, 1, 2, 5, 11, 21, 22]) assert.ok(translation[rules.select(n)], label);
      }
      for (const text of typeof translation === "string" ? [translation] : Object.values(translation)) {
        assert.ok(text && text.trim() === text && !text.includes("@@") && !text.includes("\uFFFD"), label);
        assert.deepEqual(placeholders(text), placeholders(key), label);
      }
    }
  }
});

test("bots and game events keep every command and placeholder in every language", async () => {
  const { runtime: source } = await loadLanguage("en", system);
  const menu = JSON.parse(readFileSync(join(import.meta.dirname, "../../assets/menus/rules.json"), "utf8"));
  const tokens = value => value.match(/\{\w+\}|\/(?:help|queue|id|alyp)\b|ALYP_[A-Z_]+/g)?.sort() ?? [];
  for (const code of Object.keys(languages)) {
    const catalog = await loadLanguage(code, system);
    applyLanguage(catalog);
    const { runtime, messages } = catalog;
    assert.deepEqual(Object.keys(runtime).sort(), Object.keys(source).sort(), code);
    for (const [key, value] of Object.entries(runtime)) {
      const label = code + ": " + key;
      assert.ok(!Object.hasOwn(messages, key) && value && value === value.trim() && !value.includes("\uFFFD"), label);
      assert.deepEqual(tokens(value), tokens(key), label);
    }
    if (code === "en") continue;
    for (const [, , , message] of menu) {
      assert.notEqual(sessionText(message), message, code + ": " + message);
    }
    for (const key of ["action", "page", "brawler"]) {
      assert.match(runtime[key], /^[\p{L}\p{N}_-]{1,32}$/u);
      assert.equal(runtime[key], runtime[key].toLocaleLowerCase(code));
    }
  }
  await use("en");
});

test("system preferences use the first supported language and preserve the local format", async () => {
  const preferred = systemLanguage(["invalid_tag_", "fi-FI", "fr_CA", "en"]);
  assert.deepEqual(preferred, { code: "fr", locale: "fr-CA" });
  assert.equal(systemLanguage(["pt-PT"]).code, "pt-BR");
  assert.equal(systemLanguage(["ja"]).code, "ja");
  assert.equal(systemLanguage(["frx", "ptx", "und"]).code, "en");
  for (const preference of ["", "unsupported", null, "constructor"]) {
    const selected = await loadLanguage(preference, preferred);
    assert.equal(selected.code, "fr");
    assert.equal(selected.locale, "fr-CA");
  }
  applyLanguage(await loadLanguage("de", preferred));
  assert.equal(language(), "de");
  assert.equal(formatNumber(1234.5), "1.234,5");
  assert.equal(weekStart(), 1);
  assert.equal(t("Use increments of {step}.", { step: 0.00001 }), "Verwende Schritte von 0,00001.");
  await use("en");
  assert.equal(formatNumber(1234.5), "1,234.5");
  const locale = new Intl.Locale("en-US");
  if (locale.getWeekInfo || locale.weekInfo) assert.equal(weekStart(), 0);
  assert.equal(t("Custom@@playstyle"), "Custom");
  assert.equal(t("Hey, {name}", { name: "{count}" }), "Hey, {count}");
});

test("language search accepts local names, native names and language codes", async () => {
  await use("fr");
  const items = languageOptions(system);
  assert.equal(items[0].code, "");
  for (const code of ["es", "pt", "it", "en", "de", "fr"]) {
    assert.deepEqual(items.filter(item => matchesLanguage(item, code)).map(item => item.code),
      [code === "pt" ? "pt-BR" : code]);
  }
  for (const [code, query] of [
    ["", "auto"], ["pt-BR", "pt_br"], ["pt-BR", "portugues"], ["de", "allemand"],
    ["de", "deutsch"], ["de", "german"], ["tr", "turkce"], ["ja", "日本語"], ["ko", "한국"],
  ]) {
    assert.ok(matchesLanguage(items.find(item => item.code === code), query), query);
  }
  assert.ok(!items.some(item => matchesLanguage(item, "zzzzzz")));
});

test("session labels use the current language without changing technical details", async () => {
  const status = { queue_index: 0, matches: 1, wins: 1, trophies: 123 };
  await use("fr");
  assert.equal(sessionText("Reading menu"), "Lecture du menu");
  assert.match(sessionText("Verifying CROW"), /Corbac/);
  assert.equal(sessionText("Vision ready (CPU)"), "Détection prête (CPU)");
  assert.equal(sessionText("Trace @@{state}"), "Trace @@{state}");
  assert.equal(sessionText("Touch service unavailable (service exited)"), "Service tactile indisponible (service arrêté)");
  assert.equal(sessionText("Select CROW in the lobby and confirm that name"), "Sélectionnez Corbac dans le salon, puis confirmez son nom");
  assert.equal(sessionText("CROW"), "Corbac");
  assert.equal(sessionText("Telegram rejected the bot token."), "Telegram a rejeté le jeton du bot.");
  assert.equal(sessionText("The entities model is missing. Extract the entire ZIP."), "Le modèle entities est introuvable. Extrayez tout le ZIP.");
  assert.equal(sessionText("Could not save workspace. There is not enough disk space to save the workspace."),
    "Impossible d’enregistrer l’espace de travail. " + t("There is not enough disk space to save the workspace."));
  assert.equal(sessionText("trio-rank-3"), "3e place (égalité)");
  assert.equal(sessionText("rank-7"), "Place : 7");
  assert.equal(queueProgress(status, 3), "File 1/3, 1 match, 1 victoire (123 trophées)");
  await use("en");
  assert.equal(queueProgress(status, 3), "Queue 1/3, 1 match, 1 win (123 trophies)");
});

test("plural forms follow the selected language", async () => {
  await use("pl");
  assert.equal(t("{count} matches", { count: 1 }), "1 mecz");
  assert.equal(t("{count} matches", { count: 2 }), "2 mecze");
  assert.equal(t("{count} matches", { count: 12 }), "12 meczów");
  await use("ja");
  assert.equal(t("{count} matches", { count: 3 }), "3 試合");
  await use("en");
  assert.equal(t("{count} matches", { count: 1 }), "1 match");
});

test("translated brawler names round-trip to the original profile name", async () => {
  for (const code of Object.keys(languages)) {
    const catalog = await loadLanguage(code, system);
    applyLanguage(catalog);
    for (const key of Object.keys(catalog.brawlers)) assert.ok(brawlersByKey.has(key), code + " " + key);
    for (const { name } of brawlers) {
      assert.equal(canonicalBrawler(brawlerName(name)), name, code + " " + name);
    }
    assert.equal(canonicalBrawler("My custom name"), "My custom name");
  }
  await use("fr");
  assert.equal(brawlerName("CROW"), "Corbac");
  assert.equal(canonicalBrawler("medor"), "Ruffs");
  assert.deepEqual(historyNames({ name: "corba" }).name_matches, ["Crow"]);
  const order = historyNames({ name: "", sort: "name", view: "brawlers" }).name_order;
  assert.ok(order.indexOf("Ruffs") < order.indexOf("Mortis"));
});
