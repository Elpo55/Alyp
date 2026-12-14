import React, { useEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, Download, FileInput, Gamepad2, Info, ListFilter, RefreshCw, Trophy } from "lucide-react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { IconButton } from "../ui/IconButton";
import { SearchField } from "../ui/SearchField";
import { useScrollEdges } from "./scroll-edges";
import { Dropdown } from "./dropdown";
import { DateField } from "./date-field";
import { BrawlerHistory } from "./history-brawlers";
import { TrophyHistory } from "./trophy-history";
import { PanelState } from "./panel-state";
import { errorMessage } from "./error-message";
import { recordedDuration, recordedTime, tableTime } from "./history-time";
import { matchResult, trophyChange } from "./history-result";
import { brawlersByKey } from "./brawler-catalog";
import { rosterKey } from "../roster.cjs";
import { gameModes } from "./profile";
import { brawlerName, formatNumber, t } from "./i18n";

const gameModeLabels = new Map(gameModes);
const gameModeNames = { get: mode => gameModeLabels.has(mode) ? t(gameModeLabels.get(mode)) : undefined };

function MatchDetails({ match, onClose, finalFocus }) {
  const { details = {}, trophies } = match;
  const delta = details.trophy_delta;
  const change = trophies?.after == null ? null : trophies.after - trophies.before;
  const facts = [
    [t("Brawler"), brawlerName(match.name)],
    [t("Ended"), recordedTime(match.date)],
    [t("Result"), matchResult(match.result).label],
    [t("Trophies before"), trophies?.before ?? details.current_trophies],
    [t("Trophies after"), trophies ? trophies.after ?? t("Unavailable") : null],
    [t("Confirmed trophy change"), change > 0 ? `+${change}` : change],
    [t("Estimated trophy change"), typeof delta === "number" && delta > 0 ? `+${delta}` : delta],
    [t("Win streak"), details.new_winstreak],
    [t("Playstyle"), details.playstyle_name],
    [t("Power level"), details.power_level === -1 ? null : details.power_level],
    [t("Pyla version"), details.pyla_version],
  ];
  return (
    <Dialog title={trophies ? t("Match details") : t("Pyla match details")} onClose={onClose} finalFocus={finalFocus} className="pyla-match-dialog">
      <dl className="pyla-match-facts">
        {facts.filter(([, value]) => value != null && value !== "").map(([label, value]) => (
          <div key={label}>
            <dt>{label}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
    </Dialog>
  );
}

export function History({ request, busy, exportHistory, importHistory }) {
  const [filters, setFilters] = useState({
    name: "",
    account: null,
    game_mode: "all",
    start: "",
    end: "",
    view: "matches",
    sort: "matches",
  });
  const [showFilters, setShowFilters] = useState(false);
  const [page, setPage] = useState(0);
  const [refresh, setRefresh] = useState(0);
  const [data, setData] = useState(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [importMessage, setImportMessage] = useState("");
  const [showTrophies, setShowTrophies] = useState(false);
  const [selectedMatch, setSelectedMatch] = useState(null);
  const [results, edges] = useScrollEdges(loading ? null : data);
  const snapshot = useRef(null);
  const requestedName = useRef("");
  const searchField = useRef(null);
  const detailsTrigger = useRef(null);
  useEffect(() => {
    let current = true;
    setLoading(true);
    setError("");
    const timer = setTimeout(async () => {
      requestedName.current = filters.name;
      try {
        const result = await request("historyPage", {
          ...filters,
          page,
          limit: filters.view === "matches" ? 50 : 24,
          snapshot: snapshot.current,
        });
        if (current) {
          snapshot.current = result.snapshot;
          setData({ ...result, filters });
          results.current?.scrollTo(0, 0);
        }
      } catch (e) {
        if (current) setError(errorMessage(e));
      } finally {
        if (current) setLoading(false);
      }
    }, filters.name && filters.name !== requestedName.current ? 200 : 0);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [request, filters, page, refresh]);

  function filter(key, value) {
    if (filters[key] === value) return;
    snapshot.current = null;
    setPage(0);
    setFilters((previous) => ({ ...previous, [key]: value }));
  }
  function reload() {
    snapshot.current = null;
    setPage(0);
    setRefresh((value) => value + 1);
  }
  async function importMatches() {
    setImportMessage("");
    const result = await importHistory();
    if (!result) return;
    const { imported, updated } = result;
    const messages = [];
    if (imported) messages.push(t("Imported {count} matches.", { count: imported }));
    if (updated) messages.push(t("Updated details for {count} matches.", { count: updated }));
    setImportMessage(messages.length ? messages.join(" ") : t("No new matches in this file."));
    if (messages.length) reload();
  }
  function clearFilters() {
    snapshot.current = null;
    setPage(0);
    setFilters((previous) => ({
      ...previous,
      name: "",
      account: null,
      game_mode: "all",
      start: "",
      end: "",
    }));
    searchField.current?.focus();
  }
  const pageCount = data
    ? Math.max(1, Math.ceil(data.row_total / data.limit))
    : 1;
  const showGameModes = Boolean(data?.game_modes?.length || filters.game_mode !== "all");
  const changes = React.useMemo(() => data?.view === "matches" ? data.rows.map((_, index) =>
    trophyChange(data.match_trophies?.[index], data.pyla_details?.[index])
  ) : [], [data]);
  const showChanges = changes.some(Boolean);
  const updating = loading && data?.view === filters.view && data.total > 0;
  const hasFilter =
    filters.name.trim() ||
    filters.account !== null ||
    filters.game_mode !== "all" ||
    filters.start ||
    filters.end;
  const advancedCount = [filters.account !== null, filters.game_mode !== "all", filters.start, filters.end].filter(Boolean).length;
  const emptyHistory = !loading && !error && data?.filters === filters && data.total === 0 && !hasFilter && filters.view === "matches";
  return (
    <section className="page history-page" aria-busy={loading}>
      <header className="tools spread history-heading">
        <h1>{t("History")}</h1>
        <div className="tools">
          <Button variant="outline" onClick={() => setShowTrophies(true)}>
            <Trophy aria-hidden="true" /> {t("Trophy history")}
          </Button>
          <Button variant={emptyHistory ? "default" : "ghost-muted"} disabled={busy} onClick={importMatches} aria-label={t("Import Pyla history")} title={t("Import Pyla history")}>
            <FileInput aria-hidden="true" /><span className="history-file-label">{t("Import Pyla history")}</span>
          </Button>
          {!emptyHistory && <Button variant="ghost-muted" disabled={busy} onClick={exportHistory} aria-label={t("Export all matches")} title={t("Export all matches")}>
            <Download aria-hidden="true" /><span className="history-file-label">{t("Export all matches")}</span>
          </Button>}
          <IconButton icon={RefreshCw} label={t("Refresh")} disabled={loading} onClick={reload} />
        </div>
      </header>
      {importMessage && <p className="hint" role="status">{importMessage}</p>}
      {showTrophies && (
        <TrophyHistory request={request} initialAccount={filters.account} close={() => setShowTrophies(false)} />
      )}
      {selectedMatch && (
        <MatchDetails match={selectedMatch} onClose={() => setSelectedMatch(null)} finalFocus={detailsTrigger} />
      )}
      {!emptyHistory && (
        <>
          <div className="tools spread history-view-controls">
            <div className="history-views" role="group" aria-label={t("History view")}>
              {[
                ["matches", t("Matches")],
                ["brawlers", t("Brawlers")],
                ["sessions", t("Sessions")],
              ].map(([value, label]) => (
                <Button
                  key={value}
                  variant={filters.view === value ? "secondary" : "ghost-muted"}
                  aria-pressed={filters.view === value}
                  onClick={() => filter("view", value)}
                >
                  {label}
                </Button>
              ))}
            </div>
            <div className="tools history-search-tools">
              <SearchField
                className="history-search"
                inputRef={searchField}
                label={t("Filter by brawler")}
                maxLength={80}
                value={filters.name}
                onChange={value => filter("name", value)}
              />
              {filters.view === "brawlers" && (
                <label className="history-sort">
                  <span className="sr-only">{t("Sort brawlers")}</span>
                  <Dropdown
                    label={t("Sort brawlers")}
                    value={filters.sort}
                    onChange={(value) => filter("sort", value)}
                    options={[
                      ["matches", t("Most matches")],
                      ["recent", t("Recently played")],
                      ["winrate", t("Win rate")],
                      ["name", t("Name")],
                    ]}
                  />
                </label>
              )}
              <Button variant="outline" aria-expanded={showFilters} aria-controls="history-advanced"
                onClick={() => setShowFilters(value => !value)}>
                <ListFilter aria-hidden="true" /> {t("Filters")}{advancedCount > 0 && ` (${advancedCount})`}
              </Button>
            </div>
          </div>
          <div className="history-filters fields" id="history-advanced" hidden={!showFilters}>
            {Boolean(data?.accounts?.length > 1 || filters.account !== null) && (
              <label>
                {t("Account")}
                <Dropdown
                  label={t("Filter by account")}
                  value={filters.account === null ? "all" : filters.account || "unassigned"}
                  onChange={(value) => filter("account", value === "all" ? null : value === "unassigned" ? "" : value)}
                  options={[
                    ["all", t("All accounts")],
                    ...(data?.accounts ?? []).map((tag) => [tag || "unassigned", tag ? `#${tag}` : t("Unassigned")]),
                  ]}
                />
              </label>
            )}
            {showGameModes && (
              <label>
                {t("Game mode")}
                <Dropdown
                  label={t("Filter by game mode")}
                  value={filters.game_mode}
                  onChange={(value) => filter("game_mode", value)}
                  options={[
                    ["all", t("All game modes")],
                    ...(data?.game_modes ?? []).map((mode) => [mode, gameModeNames.get(mode) ?? mode]),
                    ["unrecorded", t("Unrecorded")],
                  ]}
                />
              </label>
            )}
            <label>
              {t("From (UTC)")}
              <DateField
                label={t("From (UTC)")}
                value={filters.start}
                max={filters.end || undefined}
                onChange={(value) => filter("start", value)}
              />
            </label>
            <label>
              {t("To (UTC)")}
              <DateField
                label={t("To (UTC)")}
                value={filters.end}
                min={filters.start || undefined}
                onChange={(value) => filter("end", value)}
              />
            </label>
          </div>
        </>
      )}
      <div className="history-results overflow-fade" ref={results} role="region" aria-label={t("History results")}
        data-overflow-end={edges.end} inert={updating} tabIndex={0}>
        {loading && !updating ? (
          <PanelState loading>{t("Loading matches…")}</PanelState>
        ) : error ? (
          <PanelState error>{error}</PanelState>
        ) : data?.total > 0 ? (
          data.view === "brawlers" ? (
            <BrawlerHistory groups={data.groups} />
          ) : data.view === "sessions" ? (
            <table>
              <thead>
                <tr>
                  <th>{t("First match (UTC)")}</th>
                  <th>{t("Last match (UTC)")}</th>
                  <th>{t("Matches")}</th>
                  <th>{t("Wins")}</th>
                  <th>{t("Recorded time")}</th>
                </tr>
              </thead>
              <tbody>
                {data.groups.map((row) => (
                  <tr key={row.run || "legacy"}>
                    <td>
                      <time dateTime={row.first || undefined}>{tableTime(row.first)}</time>
                      {!row.run && (
                        <div className="hint">{t("Records without a session ID")}</div>
                      )}
                    </td>
                    <td><time dateTime={row.last || undefined}>{tableTime(row.last)}</time></td>
                    <td>{formatNumber(row.matches)}</td>
                    <td>{formatNumber(row.wins)}</td>
                    <td>{recordedDuration(row.seconds) ?? "—"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          ) : (
            <table>
              <thead>
                <tr>
                  {[t("Brawler"), t("Ended (UTC)"), t("Result"), ...(showChanges ? [t("Trophies")] : []),
                    ...(showGameModes ? [t("Game mode")] : []), t("Duration")].map(
                    (label) => (
                      <th key={label}>{label}</th>
                    ),
                  )}
                </tr>
              </thead>
              <tbody>
                {data.rows.map(
                  ([date, name, result, seconds, , gameMode], index) => {
                    const icon = brawlersByKey.get(rosterKey(name || ""))?.icon;
                    const outcome = matchResult(result);
                    const change = changes[index];
                    return (
                      <tr key={index}>
                        <td>
                          <div className="match-brawler">
                            {icon ? <img src={"brawlers/" + icon} alt="" width="28" height="28" loading="lazy" />
                              : <Gamepad2 size={28} aria-hidden="true" />}
                            {brawlerName(name) || t("Unknown")}
                          </div>
                        </td>
                        <td><time dateTime={date || undefined}>{tableTime(date)}</time></td>
                        <td>
                          <div className="history-match-result">
                            <span data-outcome={outcome.outcome}>{outcome.label}</span>
                            {(data.match_trophies?.[index] || data.pyla_details?.[index]) && (
                              <IconButton
                                icon={Info}
                                label={data.match_trophies?.[index]
                                  ? t("View match details for {brawler}", { brawler: brawlerName(name) || t("this brawler") })
                                  : t("View Pyla match details for {brawler}", { brawler: brawlerName(name) || t("this brawler") })}
                                onClick={(event) => {
                                  detailsTrigger.current = event.currentTarget;
                                  setSelectedMatch({ date, name, result, details: data.pyla_details?.[index], trophies: data.match_trophies?.[index] });
                                }}
                              />
                            )}
                          </div>
                        </td>
                        {showChanges && <td className="match-change" data-sign={change?.direction}>
                          {change ? <span title={change.description} aria-label={change.description}>{change.label}</span> : "—"}
                        </td>}
                        {showGameModes && <td>{gameModeNames.get(gameMode) || "—"}</td>}
                        <td>{recordedDuration(seconds) ?? "—"}</td>
                      </tr>
                    );
                  },
                )}
              </tbody>
            </table>
          )
        ) : (
          <PanelState
            action={
              hasFilter && (
                <Button
                  variant="ghost-muted"
                  size="sm"
                  onClick={clearFilters}
                >
                  {t("Clear filters")}
                </Button>
              )
            }
          >
            {hasFilter
              ? t("No matches for these filters.")
              : t("No matches recorded.")}
          </PanelState>
        )}
      </div>
      {data && data.total > 0 && (data.filters === filters || updating) && !error && (
        <footer className="history-footer">
          <div className="tools">
            <p className="history-count" role="status">
              {t("{count} matches", { count: data.total })}
            </p>
            {hasFilter && <Button variant="ghost-muted" size="sm" onClick={clearFilters}>{t("Clear filters")}</Button>}
          </div>
          {pageCount > 1 && (
            <nav
              className="history-pagination tools"
              aria-label={t("History pages")}
            >
              <IconButton icon={ChevronLeft} label={t("Previous")}
                disabled={loading || data.page === 0}
                onClick={() => setPage(data.page - 1)}
              />
              <span>
                {t("Page {page} of {total}", { page: data.page + 1, total: pageCount })}
              </span>
              <IconButton icon={ChevronRight} label={t("Next")}
                disabled={loading || data.page + 1 >= pageCount}
                onClick={() => setPage(data.page + 1)}
              />
            </nav>
          )}
        </footer>
      )}
    </section>
  );
}
