import React, { useEffect, useId, useRef, useState } from "react";
import { CalendarDays, ChevronLeft, ChevronRight } from "lucide-react";
import { Button } from "../ui/Button";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/Popover";
import { dateFormat, t, weekStart } from "./i18n";

const dayLength = 86400000;
const weekdayColumn = date => (date.getUTCDay() - weekStart() + 7) % 7;
const iso = (date) => date.toISOString().split("T")[0];
function dateOf(value) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value) || value.startsWith("0000"))
    return null;
  const date = new Date(value + "T00:00:00Z");
  return Number.isFinite(date.getTime()) && iso(date) === value ? date : null;
}
function monthShift(value, offset) {
  const date = dateOf(value);
  const day = date.getUTCDate();
  date.setUTCDate(1);
  date.setUTCMonth(date.getUTCMonth() + offset);
  const last = new Date(date);
  last.setUTCMonth(last.getUTCMonth() + 1);
  last.setUTCDate(0);
  date.setUTCDate(Math.min(day, last.getUTCDate()));
  return iso(date);
}

export function DateField({ label, value, onChange, min = "", max = "" }) {
  const today = iso(new Date());
  const [draft, setDraft] = useState(value);
  const [open, setOpen] = useState(false);
  const [cursor, setCursor] = useState(value || today);
  const [month, setMonth] = useState((value || today).slice(0, 7) + "-01");
  const activeDay = useRef(null);
  const errorId = useId();
  const focusDay = useRef(false);
  const allowed = (day) =>
    !!dateOf(day) && (!min || day >= min) && (!max || day <= max);
  const invalid = !!draft && !allowed(draft);
  useEffect(() => setDraft(value), [value]);
  useEffect(() => {
    if (focusDay.current) {
      activeDay.current?.focus();
      focusDay.current = false;
    }
  }, [cursor]);
  function show(next) {
    if (next) {
      let start = value || today;
      if (min && start < min) start = min;
      if (max && start > max) start = max;
      setCursor(start);
      setMonth(start.slice(0, 7) + "-01");
    }
    setOpen(next);
  }
  function choose(day) {
    if (day && !allowed(day)) return;
    setDraft(day);
    onChange(day);
    setOpen(false);
  }
  function move(value, event) {
    const date = dateOf(value);
    const column = weekdayColumn(date);
    const offsets = {
      ArrowLeft: -1,
      ArrowRight: 1,
      ArrowUp: -7,
      ArrowDown: 7,
      Home: -column,
      End: 6 - column,
    };
    let next;
    if (Object.hasOwn(offsets, event.key))
      next = iso(new Date(date.getTime() + offsets[event.key] * dayLength));
    else if (event.key === "PageUp" || event.key === "PageDown")
      next = monthShift(value, event.key === "PageUp" ? -1 : 1);
    else return;
    event.preventDefault();
    if (min && next < min) next = min;
    if (max && next > max) next = max;
    if (!allowed(next)) return;
    focusDay.current = next !== cursor;
    setCursor(next);
    setMonth(next.slice(0, 7) + "-01");
  }
  function changeMonth(offset) {
    let next = monthShift(cursor, offset);
    if (!dateOf(next)) return;
    if (min && next < min) next = min;
    if (max && next > max) next = max;
    setMonth(next.slice(0, 7) + "-01");
    setCursor(next);
  }
  const first = dateOf(month);
  const start = first.getTime() - weekdayColumn(first) * dayLength;
  const weekday = dateFormat({ weekday: "short", timeZone: "UTC" });
  const accessibleDate = dateFormat({ dateStyle: "full", timeZone: "UTC" });
  const days = Array.from(
    { length: 42 },
    (_, index) => new Date(start + index * dayLength),
  );
  return (
    <span className="date-field">
      <Popover open={open} onOpenChange={show}>
        <span className="date-control">
          <input
            aria-label={label}
            aria-invalid={invalid || undefined}
            aria-describedby={invalid ? errorId : undefined}
            placeholder={t("YYYY-MM-DD")}
            value={draft}
            onKeyDown={(event) => {
              if (event.key === "Escape" && invalid) setDraft(value);
            }}
            onChange={(event) => {
              const next = event.target.value;
              setDraft(next);
              if (!next || allowed(next)) onChange(next);
            }}
          />
          <PopoverTrigger
            render={
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={t("Choose {field} date", { field: label })}
              />
            }
          >
            <CalendarDays />
          </PopoverTrigger>
        </span>
        <PopoverPopup aria-label={t("{field} calendar", { field: label })} initialFocus={activeDay}>
          <div className="date-calendar">
            <div className="calendar-heading">
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={t("Previous month")}
                disabled={
                  month === "0001-01-01" ||
                  (min && min.slice(0, 7) >= month.slice(0, 7))
                }
                onClick={() => changeMonth(-1)}
              >
                <ChevronLeft />
              </Button>
              <strong aria-live="polite">
                {dateFormat({
                  month: "long",
                  year: "numeric",
                  timeZone: "UTC",
                }).format(first)}
              </strong>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={t("Next month")}
                disabled={
                  month === "9999-12-01" ||
                  (max && max.slice(0, 7) <= month.slice(0, 7))
                }
                onClick={() => changeMonth(1)}
              >
                <ChevronRight />
              </Button>
            </div>
            <div
              role="grid"
              aria-label={t("Calendar dates")}
              className="calendar-grid"
            >
              <div role="row">
                {days.slice(0, 7).map((day) => (
                  <span role="columnheader" key={iso(day)}>
                    {weekday.format(day)}
                  </span>
                ))}
              </div>
              {Array.from({ length: 6 }, (_, week) => (
                <div role="row" key={week}>
                  {days.slice(week * 7, week * 7 + 7).map((date) => {
                    const day = iso(date);
                    return (
                      <span
                        role="gridcell"
                        key={day}
                        aria-selected={day === value}
                      >
                        <Button
                          variant={day === value ? "default" : "ghost"}
                          size="icon-sm"
                          aria-label={accessibleDate.format(date)}
                          aria-current={day === today ? "date" : undefined}
                          data-outside={day.slice(0, 7) !== month.slice(0, 7)}
                          tabIndex={day === cursor ? 0 : -1}
                          ref={day === cursor ? activeDay : undefined}
                          disabled={!allowed(day)}
                          onKeyDown={(event) => move(day, event)}
                          onClick={() => choose(day)}
                        >
                          {date.getUTCDate()}
                        </Button>
                      </span>
                    );
                  })}
                </div>
              ))}
            </div>
            <div className="calendar-actions">
              <Button variant="ghost" size="sm" onClick={() => choose("")}>
                {t("Clear")}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                disabled={!allowed(today)}
                onClick={() => choose(today)}
              >
                {t("Today")}
              </Button>
            </div>
          </div>
        </PopoverPopup>
      </Popover>
      {invalid && (
        <span id={errorId} className="date-error" role="alert">
          {t("Use YYYY-MM-DD within the selected date range.")}
        </span>
      )}
    </span>
  );
}
