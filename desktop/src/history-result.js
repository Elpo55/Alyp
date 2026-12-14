import { formatNumber, msg, t } from "./i18n/index.js";

const outcomes = new Map([
  ["win", { label: msg("Win"), outcome: "win" }],
  ["loss", { label: msg("Loss"), outcome: "loss" }],
  ["draw", { label: msg("Draw"), outcome: "draw" }],
  ["trio-rank-1", { label: msg("Rank 1 (win)"), outcome: "win" }],
  ["trio-rank-2", { label: msg("Rank 2 (win)"), outcome: "win" }],
  ["trio-rank-3", { label: msg("Rank 3 (draw)"), outcome: "draw" }],
  ["trio-rank-4", { label: msg("Rank 4 (loss)"), outcome: "loss" }],
]);

export function matchResult(value) {
  const known = outcomes.get(value);
  if (known) return { ...known, label: t(known.label) };
  const rank = /^rank-(\d{1,2})$/.exec(value);
  if (rank) return { label: t("Rank {rank}", { rank: rank[1] }), outcome: rank[1] === "1" ? "win" : "loss" };
  return { label: value && value !== "unknown" ? value : t("Unknown") };
}

export function trophyChange(trophies, details) {
  const confirmed = Number.isSafeInteger(trophies?.before) && Number.isSafeInteger(trophies?.after);
  const amount = confirmed ? trophies.after - trophies.before : details?.trophy_delta;
  if (!Number.isSafeInteger(amount)) return null;
  const signed = formatNumber(amount, { signDisplay: "exceptZero" });
  return {
    label: confirmed ? signed : "≈" + signed,
    description: confirmed
      ? t("{before} to {after} trophies", { before: trophies.before, after: trophies.after })
      : t("Estimated change: {change} trophies", { change: signed }),
    direction: Math.sign(amount),
  };
}
