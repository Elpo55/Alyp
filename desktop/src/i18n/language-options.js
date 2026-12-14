import { compare, language, languages, t } from "./index.js";

function searchKey(value) {
  return value.normalize("NFKD").toLowerCase().replace(/\p{M}/gu, "")
    .replaceAll("ı", "i").replaceAll("ł", "l").replace(/[^\p{L}\p{N}]/gu, "");
}

const byCode = new Map(Object.keys(languages).flatMap(code => [
  [searchKey(code), code], [code.split("-")[0], code],
]));

export function languageOptions(system) {
  const local = new Intl.DisplayNames(language(), { type: "language" });
  const english = new Intl.DisplayNames("en", { type: "language" });
  const items = Object.entries(languages).map(([code, name]) => {
    const aliases = [code, name, local.of(code), english.of(code)].filter(Boolean).map(searchKey);
    return { code, name, flag: code, aliases };
  });
  items.sort((a, b) => compare(a.name, b.name));
  const name = t("System language");
  items.unshift({
    code: "",
    name,
    flag: system.code,
    aliases: [searchKey(name), "system", "auto"],
  });
  return items;
}

export function matchesLanguage(item, query) {
  const key = searchKey(query);
  const exact = byCode.get(key);
  if (exact) return item.code === exact;
  return item.aliases.some(alias => alias.includes(key));
}
