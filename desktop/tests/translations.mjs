// Checks that every language covers the interface text marked with t(), tx() or msg().
// node tests/translations.mjs          run the checks (also part of npm test)
// node tests/translations.mjs --keys   print the extracted English keys as JSON
// node tests/translations.mjs --long   also list translations much longer than English
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const languages = ["fr", "es", "pt-BR", "ru"];

function sources(directory) {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const file = path.join(directory, entry.name);
    if (entry.isDirectory()) return entry.name === "i18n" ? [] : sources(file);
    return /\.(jsx?|tsx?|cjs)$/.test(entry.name) ? [file] : [];
  });
}

export function extractKeys() {
  const keys = new Map();
  const call = /\b(?:t|tx|msg)\(\s*"((?:[^"\\]|\\.)*)"/g;
  for (const file of [...sources(path.join(root, "src")), ...sources(path.join(root, "ui"))]) {
    const text = fs.readFileSync(file, "utf8");
    for (const match of text.matchAll(call)) {
      const key = JSON.parse(`"${match[1]}"`);
      if (!keys.has(key)) keys.set(key, path.relative(root, file).replaceAll("\\", "/"));
    }
  }
  return keys;
}

const placeholders = (text) => [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();
const forms = (entry) => (typeof entry === "object" ? Object.values(entry) : [entry]);
const display = (key) => key.replace(/@@[^@]*$/, "");

async function dictionary(name) {
  return (await import(`../src/i18n/${name}.js`)).default;
}

if (process.argv.includes("--keys")) {
  console.log(JSON.stringify([...extractKeys().keys()], null, 2));
  process.exit(0);
}

const keys = extractKeys();
const en = await dictionary("en");

test("English plural entries cover every {count} key", () => {
  for (const key of keys.keys()) {
    if (!placeholders(key).includes("count")) continue;
    assert.equal(typeof en[key], "object", `en.js needs { one, other } for "${key}"`);
    for (const category of ["one", "other"]) assert.ok(en[key][category], `en.js "${key}" lacks ${category}`);
  }
  for (const key of Object.keys(en)) assert.ok(keys.has(key), `en.js has an unused key "${key}"`);
});

for (const language of languages) {
  test(`${language} translates every interface text`, async () => {
    const dict = await dictionary(language);
    const categories = new Intl.PluralRules(language).resolvedOptions().pluralCategories;
    const missing = [...keys.keys()].filter((key) => !dict[key]);
    assert.deepEqual(missing, [], `${language}.js is missing ${missing.length} keys`);
    const unused = Object.keys(dict).filter((key) => !keys.has(key));
    assert.deepEqual(unused, [], `${language}.js has unused keys`);
    for (const key of keys.keys()) {
      const entry = dict[key];
      const expected = placeholders(display(key));
      if (expected.includes("count")) {
        assert.equal(typeof entry, "object", `${language} "${key}" needs plural forms`);
        for (const category of categories) {
          if (category === "zero" || category === "two") continue;
          if (category === "many" && language !== "ru") continue;
          assert.ok(entry[category], `${language} "${key}" lacks the "${category}" form`);
        }
      } else {
        assert.equal(typeof entry, "string", `${language} "${key}" must be text`);
      }
      for (const form of forms(entry)) {
        assert.deepEqual(placeholders(form), expected, `${language} "${key}" changes the placeholders: "${form}"`);
      }
    }
  });
}

if (process.argv.includes("--long")) {
  for (const language of languages) {
    const dict = await dictionary(language);
    for (const key of keys.keys()) {
      const source = forms(en[key] ?? display(key)).at(-1);
      const target = forms(dict[key] ?? "").at(-1);
      if (source.length <= 24 && target.length > Math.max(source.length * 1.6, source.length + 8)) {
        console.log(`${language}\t${keys.get(key)}\t${source} → ${target}`);
      }
    }
  }
}
