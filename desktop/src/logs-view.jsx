import React, { useEffect, useLayoutEffect, useState } from "react";
import { ArrowDownToLine, ChevronLeft, ChevronRight, CircleAlert, Download, FolderOpen, ListFilter, Monitor, RefreshCw } from "lucide-react";
import { Button } from "../ui/Button";
import { IconButton } from "../ui/IconButton";
import { SearchField } from "../ui/SearchField";
import { Dropdown } from "./dropdown";
import { PanelState } from "./panel-state";
import { errorMessage } from "./error-message";
import { dateFormat, formatNumber, language, runtimeText, t } from "./i18n";

const sessionDate = stamp => dateFormat({
  day: "numeric",
  month: "short",
  year: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
}).format(stamp);
const eventTime = stamp => dateFormat({
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hourCycle: "h23",
}).format(stamp);

export function Logs({
  request,
  active,
  minimized,
  busy,
  exportLogs,
  logError,
  dropped,
  recording,
  openRecordings,
}) {
  const [search, setSearch] = useState("");
  const [shownSearch, setShownSearch] = useState("");
  const [level, setLevel] = useState("all");
  const [refresh, setRefresh] = useState(0);
  const [rows, setRows] = useState([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [follow, setFollow] = useState(true);
  const [pages, setPages] = useState([]);
  const [older, setOlder] = useState(null);
  const before = pages.at(-1) ?? null;
  const locale = language();
  const live = active && follow && before === null;
  const loaded = React.useRef(null);
  const lastSearch = React.useRef("");
  const searchField = React.useRef(null);
  const consoleRef = React.useRef(null);
  const pageEdge = React.useRef(null);
  const hasFilters = Boolean(search || level !== "all");
  function clearSearch() {
    setSearch("");
    setPages([]);
    searchField.current?.focus();
  }
  useEffect(() => {
    if (minimized) return;
    let current = true;
    let timer;
    const query = JSON.stringify([search, level, before, locale]);
    const cached = loaded.current?.query === query;
    const refreshing = cached && loaded.current.refresh !== refresh;
    if (cached && !follow && !refreshing) {
      setLoading(false);
      return;
    }
    let revision = cached ? loaded.current.revision : null;
    if (!cached) loaded.current = null;
    if (!cached || refreshing) setLoading(true);
    setError("");
    async function poll() {
      try {
        const result = await request("events", {
          search,
          level,
          before,
          revision,
          include_id: true,
        });
        if (current) {
          revision = result.revision;
          loaded.current = { query, revision, refresh };
          if (result.rows) {
            setRows(result.rows);
            setShownSearch(search.trim());
            setOlder(result.older ?? null);
          }
          setError("");
        }
      } catch (e) {
        if (current) {
          if (!loaded.current) {
            setRows([]);
            setOlder(null);
          }
          setError(errorMessage(e));
        }
      } finally {
        if (current) {
          setLoading(false);
          if (live) timer = setTimeout(poll, 2000);
        }
      }
    }
    const typing = search && lastSearch.current !== search;
    lastSearch.current = search;
    timer = setTimeout(poll, typing ? 200 : 0);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [request, search, level, before, refresh, follow, live, minimized, locale]);

  useLayoutEffect(() => {
    if (loading) return;
    const viewport = consoleRef.current;
    if (viewport && pageEdge.current) {
      viewport.scrollTop = pageEdge.current === "bottom" ? viewport.scrollHeight : 0;
    }
    pageEdge.current = null;
  }, [rows, loading]);

  useLayoutEffect(() => {
    const viewport = consoleRef.current;
    if (follow && viewport && !loading) viewport.scrollTop = viewport.scrollHeight;
  }, [follow, rows, loading]);

  useLayoutEffect(() => {
    const viewport = consoleRef.current;
    if (!follow || !viewport) return;
    const observer = new ResizeObserver(() => {
      viewport.scrollTop = viewport.scrollHeight;
    });
    observer.observe(viewport);
    return () => observer.disconnect();
  }, [follow]);

  function changePage(next, edge) {
    pageEdge.current = edge;
    setFollow(false);
    setPages(next);
    consoleRef.current?.focus({ preventScroll: true });
  }

  const emptyLog = !active && !hasFilters && !pages.length && !rows.length && !loading && !error;
  return (
    <section className="page logs-page">
      <header className="logs-heading">
        <h1>{t("Logs")}</h1>
        <div className="tools">
          <Button variant="ghost-muted" disabled={busy} onClick={openRecordings}>
            <FolderOpen aria-hidden="true" /> {t("Recordings folder")}
          </Button>
          {!emptyLog && <Button variant="outline" disabled={busy} onClick={exportLogs}>
            <Download aria-hidden="true" /> {t("Export logs")}
          </Button>}
        </div>
      </header>
      <div className="console-filters">
        <SearchField
          inputRef={searchField}
          label={t("Search events")}
          value={search}
          maxLength={200}
          onChange={value => { setPages([]); setSearch(value); }}
        />
        <Dropdown
          label={t("Level")}
          icon={ListFilter}
          value={level}
          onChange={(value) => {
            setPages([]);
            setLevel(value);
          }}
          options={[
            ["all", t("All levels")],
            ["info", t("Info")],
            ["error", t("Errors")],
          ]}
        />
        <IconButton icon={RefreshCw} label={t("Refresh")} disabled={loading}
          onClick={() => setRefresh((value) => value + 1)} />
      </div>
      {error && rows.length > 0 && <p role="alert">{error}</p>}
      {recording && (
        <div className="log-recording" role="status">
          <strong>{recording.saved
            ? t("Diagnostic recording saved")
            : recording.error
              ? t("Recording failed. {error}", { error: runtimeText(recording.error) })
              : recording.active
                ? t("Recording diagnostic trace")
                : t("Diagnostic recording stopped")}</strong>
          <span>{t("{size} MB", { size: formatNumber(recording.bytes / 1024 / 1024, { minimumFractionDigits: 1, maximumFractionDigits: 1 }) })}</span>
          {recording.saved && recording.error && (
            <p role="alert">{runtimeText(recording.error)}</p>
          )}
          {recording.limit_reached && <p>{recording.limit_kind === "entries"
            ? t("Archive entry limit reached") : t("Recording size limit reached")}</p>}
          {recording.saved && recording.frames_written === 0 && (
            <p>{t("No frames were saved for replay.")}</p>
          )}
          {recording.dropped > 0 && <p>{t("{count} events skipped", { count: recording.dropped })}</p>}
          {recording.skipped_frames > 0 && (
            <p>{t("{count} sampled frames skipped", { count: recording.skipped_frames })}</p>
          )}
        </div>
      )}
      {logError && (
        <p role="alert">{t("Some session events could not be saved. {error}", { error: runtimeText(logError) })}</p>
      )}
      {dropped > 0 && (
        <p role="status">
          {t("{count} session events were not saved.", { count: dropped })}
        </p>
      )}
      <div className="log-console">
        <div
          ref={consoleRef}
          className="console-viewport"
          role="region"
          aria-label={t("Session output")}
          aria-busy={loading}
          tabIndex={0}
          onScroll={(event) => {
            const viewport = event.currentTarget;
            if (
              viewport.scrollHeight -
                viewport.scrollTop -
                viewport.clientHeight >
              24
            )
              setFollow(false);
          }}
        >
          {loading && !rows.length ? (
            <PanelState loading>{t("Loading events…")}</PanelState>
          ) : error && !rows.length ? (
            <PanelState error>{error}</PanelState>
          ) : !rows.length ? (
            <PanelState
              action={
                hasFilters && (
                  <Button
                    variant="ghost-muted"
                    size="sm"
                    onClick={() => {
                      clearSearch();
                      setLevel("all");
                    }}
                  >
                    {t("Clear filters")}
                  </Button>
                )
              }
            >
              {hasFilters
                ? t("No events for these filters.")
                : t("No session events recorded.")}
            </PanelState>
          ) : (
            <ConsoleSessions rows={rows} search={shownSearch} />
          )}
        </div>
        <footer className="console-bar">
          <h2>{live ? t("Live events") : active ? t("Paused view") : t("Saved events")}</h2>
          <div className="tools">
            {older !== null && (
              <Button
                variant="ghost-muted"
                size="sm"
                disabled={loading}
                onClick={() => changePage(
                  pages.length ? [...pages, older] : [rows[0][6] + 1, older],
                  "bottom",
                )}
              >
                <ChevronLeft aria-hidden="true" /> {t("Older")}
              </Button>
            )}
            {pages.length > 1 && (
              <Button
                variant="ghost-muted"
                size="sm"
                disabled={loading}
                onClick={() => changePage(pages.slice(0, -1), "top")}
              >
                {t("Newer")} <ChevronRight aria-hidden="true" />
              </Button>
            )}
            {!emptyLog && <Button
              variant="ghost-muted"
              size="sm"
              aria-pressed={follow}
              onClick={() => {
                setPages([]);
                setFollow((value) => !value);
              }}
            >
              <ArrowDownToLine aria-hidden="true" /> {t("Follow latest")}
            </Button>}
          </div>
        </footer>
      </div>
    </section>
  );
}

const ConsoleSessions = React.memo(function ConsoleSessions({ rows, search }) {
  const groups = React.useRef(null);
  useLayoutEffect(() => {
    const root = groups.current.parentElement;
    const sections = Array.from(groups.current.children);
    let current;
    function pinSession() {
      const top = root.getBoundingClientRect().top;
      const next = sections.find(section => section.lastElementChild.getBoundingClientRect().bottom > top);
      if (current === next) return;
      current?.removeAttribute("data-current");
      next?.setAttribute("data-current", "");
      current = next;
    }
    pinSession();
    const observer = new IntersectionObserver(pinSession, { root });
    for (const section of sections) observer.observe(section.lastElementChild);
    return () => {
      observer.disconnect();
      current?.removeAttribute("data-current");
    };
  }, [rows]);
  const highlight = React.useMemo(
    () => search ? new RegExp("(" + RegExp.escape(search) + ")", "iu") : null,
    [search],
  );
  const sessions = [];
  for (let index = rows.length - 1; index >= 0; index--) {
    const row = rows[index];
    const [time, serial, mode, , , run] = row;
    const stamp = Date.parse(time);
    const date = new Date(stamp);
    const day =
      date.getFullYear() * 10000 + (date.getMonth() + 1) * 100 + date.getDate();
    const key = JSON.stringify([run, serial, mode, day]);
    if (sessions.at(-1)?.key !== key)
      sessions.push({
        key,
        serial,
        time,
        label: Number.isFinite(stamp)
          ? sessionDate(stamp)
          : t("Unknown date"),
        rows: [],
      });
    sessions.at(-1).rows.push({ row, stamp });
  }

  return (
    <div className="console-sessions" ref={groups}>
      {sessions.map((session, i) => (
        <section key={session.key + i} className="console-session">
          <header>
            <span><Monitor size={14} aria-hidden="true" />{session.serial || t("Unknown device")}</span>
            <time dateTime={session.time} title={t("First event shown")}>
              {session.label}
            </time>
          </header>
          <ol className="console-lines">
            {session.rows.map(
              ({ row: [time, , , severity, message, , id], stamp }, index) => (
                <ConsoleLine
                  key={id ?? time + ":" + index}
                  {...{ time, severity, message, stamp, highlight }}
                />
              ),
            )}
          </ol>
        </section>
      ))}
    </div>
  );
});

const ConsoleLine = React.memo(function ConsoleLine({
  time,
  severity,
  message,
  stamp,
  highlight,
}) {
  return (
    <li data-level={severity}>
      <time dateTime={time} title={Number.isFinite(stamp) ? sessionDate(stamp) : undefined}>
        {Number.isFinite(stamp) ? eventTime(stamp) : t("Unknown")}
      </time>
      <span className="console-message">
        {severity === "error" && (
          <CircleAlert className="log-error-icon" size={14} role="img" aria-label={t("Error")} />
        )}
        {highlight ? message.split(highlight).map((part, index) =>
          index % 2 ? <mark key={index}>{part}</mark> : part
        ) : message}
      </span>
    </li>
  );
});
