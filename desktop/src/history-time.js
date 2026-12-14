import { dateFormat, language, t } from "./i18n/index.js";

const format = () => dateFormat({
  year: "numeric",
  month: "numeric",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
  second: "2-digit",
  timeZone: "UTC",
  timeZoneName: "short",
});

const compact = () => dateFormat({
  day: "numeric", month: "short", year: "numeric",
  hour: "2-digit", minute: "2-digit", second: "2-digit", timeZone: "UTC",
});

export function recordedTime(value, formatter = format()) {
  if (typeof value !== "string") return t("Unknown");
  const utc = /^\d{4}-\d\d-\d\d[ T]\d\d:\d\d(?::\d\d(?:\.\d+)?)?$/.test(value)
    ? value.replace(" ", "T") + "Z"
    : value;
  const timestamp = Date.parse(utc);
  return Number.isFinite(timestamp) ? formatter.format(timestamp) : t("Unknown");
}

export const tableTime = value => recordedTime(value, compact());

export function recordedDuration(seconds) {
  if (!Number.isFinite(seconds) || seconds <= 0) return null;
  if (seconds < 1) return t("<1s");
  const total = Math.round(seconds);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const remainder = total % 60;
  if (typeof Intl.DurationFormat === "function") {
    return new Intl.DurationFormat(language(), { style: "narrow" })
      .format({ hours, minutes, seconds: remainder });
  }
  return [hours && `${hours}h`, minutes && `${minutes}m`, remainder && `${remainder}s`]
    .filter(Boolean)
    .join(" ");
}
