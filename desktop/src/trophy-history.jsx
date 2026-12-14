import React, { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Dropdown } from "./dropdown";
import { PanelState } from "./panel-state";
import { errorMessage } from "./error-message";
import { recordedTime } from "./history-time";
import { matchResult } from "./history-result";
import { brawlerName, compare, dateFormat, formatNumber, t } from "./i18n";

const emptySeries = [];
const height = 210;
const left = 52;
const top = 26;
const bottom = height - top;
const dateLabel = stamp => dateFormat({
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
  timeZone: "UTC",
  timeZoneName: "short",
}).format(stamp);
const signed = value => formatNumber(value, { signDisplay: "exceptZero" });

function chartGeometry(points, width) {
  const right = width - 12;
  let min = points[0][2];
  let max = min;
  for (const [, , value] of points) {
    min = Math.min(min, value);
    max = Math.max(max, value);
  }
  const targetStep = Math.max(1, (max - min) / 4, max * Number.EPSILON);
  const magnitude = 10 ** Math.floor(Math.log10(targetStep));
  const tickStep = [1, 2, 5, 10].find(unit => unit * magnitude >= targetStep) * magnitude;
  const low = min === max ? Math.max(0, min - 2 * tickStep) : Math.floor(min / tickStep) * tickStep;
  const high = min === max ? low + 4 * tickStep : Math.ceil(max / tickStep) * tickStep;
  const scaleY = value => bottom - (bottom - top) * (value - low) / (high - low);
  const ticks = Array.from({ length: Math.round((high - low) / tickStep) + 1 }, (_, i) => low + i * tickStep);
  const step = (right - left) / (points.length - 1);
  const position = (index) => ({
    x: left + index * step,
    y: scaleY(points[index][2]),
  });
  const last = points.length - 1;
  const indices = [0];
  const bucketSize = Math.max(1, Math.ceil(1 / step));
  for (let first = 1; first < last; first += bucketSize) {
    const end = Math.min(last, first + bucketSize);
    let low = first, high = first;
    for (let i = first + 1; i < end; i++) {
      if (points[i][2] < points[low][2]) low = i;
      if (points[i][2] > points[high][2]) high = i;
    }
    indices.push(Math.min(low, high));
    if (low !== high) indices.push(Math.max(low, high));
  }
  indices.push(last);
  const coords = indices.map(position);
  const slopes = coords.slice(1).map((b, i) => (b.y - coords[i].y) / (b.x - coords[i].x));
  const tangent = i => {
    const a = slopes[i - 1] ?? slopes[i];
    const b = slopes[i] ?? a;
    return a * b > 0 ? 2 * a * b / (a + b) : 0;
  };
  const pair = (x, y) => `${x.toFixed(1)},${y.toFixed(1)}`;
  let line = "M" + pair(coords[0].x, coords[0].y);
  for (let i = 1; i < coords.length; i++) {
    const a = coords[i - 1], b = coords[i];
    const third = (b.x - a.x) / 3;
    line += ` C${pair(a.x + third, a.y + third * tangent(i - 1))} ${pair(b.x - third, b.y - third * tangent(i))} ${pair(b.x, b.y)}`;
  }
  const markers = (points.length <= 6 ? indices : []).map(index => {
    const { x, y } = position(index);
    const { outcome } = matchResult(points[index][5]);
    return <circle key={index} className="chart-point" data-result={outcome}
      cx={x} cy={y} r="3" />;
  });
  return { right, ticks, scaleY, step, position, line, markers };
}

function TrophyChart({ points, allBrawlers }) {
  const [width, setWidth] = useState(640);
  const [active, setActive] = useState(null);
  const scroll = useRef(null);
  const svg = useRef(null);
  const tooltip = useRef(null);
  const pointer = useRef(null);
  const guide = useRef(null);
  const keyboardIndex = useRef(null);
  const gradient = useId();
  const { right, ticks, scaleY, step, position, line, markers } = useMemo(
    () => chartGeometry(points, width), [points, width],
  );
  const selected = active === null || active >= points.length ? null : position(active);
  const dates = useMemo(() => {
    const first = points[0][0], last = points.at(-1)[0];
    const middle = points[Math.floor(points.length / 2)][0];
    return width >= 550 && middle !== first && middle !== last ? [first, middle, last] : [first, last];
  }, [points, width]);

  useLayoutEffect(() => {
    const plot = scroll.current;
    const measure = () => setWidth(Math.max(left + 16, plot.clientWidth));
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(plot);
    return () => observer.disconnect();
  }, []);

  const placeInspector = useCallback(() => {
    const viewport = scroll.current;
    const transform = svg.current?.getScreenCTM();
    if (!viewport || !transform) return;
    const bounds = viewport.getBoundingClientRect();
    let anchor = pointer.current;
    let plotX;
    if (anchor) {
      if (anchor.x < bounds.left || anchor.x > bounds.left + viewport.clientWidth ||
          anchor.y < bounds.top || anchor.y > bounds.top + viewport.clientHeight) {
        pointer.current = null;
        setActive(null);
        return;
      }
      const local = anchor.matrixTransform(transform.inverse());
      plotX = Math.max(left, Math.min(right, local.x));
      setActive(Math.round((plotX - left) / step));
    } else if (keyboardIndex.current !== null) {
      const point = position(keyboardIndex.current);
      plotX = point.x;
      anchor = new DOMPoint(point.x, point.y).matrixTransform(transform);
    } else return;
    if (guide.current) {
      guide.current.setAttribute("x1", plotX);
      guide.current.setAttribute("x2", plotX);
    }
    const card = tooltip.current;
    if (!card) return;
    const fit = (coordinate, size, extent) => {
      const near = coordinate + 12;
      const preferred = near + size <= extent ? near : coordinate - size - 12;
      return Math.max(0, Math.min(extent - size, preferred));
    };
    const x = fit(anchor.x - bounds.left, card.offsetWidth, viewport.clientWidth);
    const y = fit(anchor.y - bounds.top, card.offsetHeight, viewport.clientHeight);
    card.style.transform = `translate(${x}px, ${y}px)`;
  }, [position, right, step]);

  useLayoutEffect(() => {
    if (active !== null) placeInspector();
  }, [active, placeInspector]);

  function inspect(event) {
    keyboardIndex.current = null;
    pointer.current = new DOMPoint(event.clientX, event.clientY);
    placeInspector();
  }

  function dismiss() {
    pointer.current = null;
    keyboardIndex.current = null;
    setActive(null);
  }

  function move(event) {
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const last = points.length - 1;
    const current = active ?? last;
    const index = event.key === "Home" ? 0
      : event.key === "End" ? last
      : event.key === "ArrowLeft" ? Math.max(0, current - 1)
      : Math.min(last, current + 1);
    pointer.current = null;
    keyboardIndex.current = index;
    setActive(index);
    placeInspector();
  }

  return (
    <div
      className="trophy-chart"
      role="group"
      tabIndex={0}
      aria-label={t("Trophy chart. Use the arrow keys to inspect matches.")}
      onKeyDown={move}
      onBlur={dismiss}
    >
      <div className="trophy-chart-scroll" ref={scroll}>
        <svg ref={svg} width={width} height={height} viewBox={`0 0 ${width} ${height}`}
          aria-hidden="true" onPointerMove={inspect} onPointerDown={inspect}
          onPointerLeave={() => { if (pointer.current) dismiss(); }} onPointerCancel={dismiss}>
          <defs>
            <linearGradient id={gradient} x2="0%" y2="100%">
              <stop offset="0%" stopColor="currentColor" stopOpacity="0.15" />
              <stop offset="100%" stopColor="currentColor" stopOpacity="0.035" />
            </linearGradient>
          </defs>
          <g className="chart-axis">
            {ticks.map(value => (
              <g key={value}>
                <line x1={left} x2={right} y1={scaleY(value)} y2={scaleY(value)} />
                <text x={left - 8} y={scaleY(value)} dy=".35em" textAnchor="end">
                  {formatNumber(value, { notation: value >= 100000 ? "compact" : "standard" })}
                </text>
              </g>
            ))}
          </g>
          <path d={`${line} L${right},${bottom} L${left},${bottom} Z`} fill={`url(#${gradient})`} />
          <path className="chart-series" d={line} fill="none" stroke="currentColor"
            strokeWidth="2" strokeLinejoin="round" strokeLinecap="round" />
          {markers}
          {selected && (
            <g className="chart-crosshair">
              <line ref={guide} y1={top} y2={bottom} />
              <circle cx={selected.x} cy={selected.y} r="5" />
            </g>
          )}
        </svg>
      </div>
      <div className="chart-dates">
        {dates.map((date, index) => <time key={index} dateTime={date}>{dateLabel(Date.parse(date))}</time>)}
      </div>
      {selected && (
        <output className="chart-tooltip" ref={tooltip} aria-live={pointer.current ? "off" : "polite"}>
          <time dateTime={points[active][0]}>{dateLabel(Date.parse(points[active][0]))}</time>
          <strong>
            {allBrawlers
              ? t("{count} tracked trophies", { count: points[active][2] })
              : t("{count} trophies", { count: points[active][2] })}
          </strong>
          <span className="chart-match-change">
            <span>{matchResult(points[active][5]).label}</span>
            <b aria-label={t("{count} trophies in this match", { count: points[active][4] })}>
              {signed(points[active][4])}
            </b>
          </span>
        </output>
      )}
    </div>
  );
}

export function TrophyHistory({ request, initialAccount, close }) {
  const [account, setAccount] = useState(initialAccount);
  const [name, setName] = useState(null);
  const [data, setData] = useState(null);
  const [range, setRange] = useState("page");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [page, setPage] = useState(0);
  const series = data?.chart ?? data?.points ?? emptySeries;
  const pageSize = data?.points.length ?? 0;
  const end = series.length - page * pageSize;
  const pagePoints = useMemo(
    () => page ? series.slice(Math.max(0, end - pageSize), end) : data?.points ?? emptySeries,
    [data?.points, series, end, pageSize, page],
  );
  const brawlerOptions = useMemo(() => (data?.brawlers ?? [])
    .map(option => typeof option === "string" ? [option, brawlerName(option)] : [option[0], brawlerName(option[1])])
    .sort((a, b) => compare(a[1], b[1])), [data?.brawlers]);
  const hasNewerPage = page > 0;
  const hasOlderPage = end > pageSize;
  useEffect(() => {
    let current = true;
    setLoading(true);
    setError("");
    request("trophyHistory", { brawler: name, account })
      .then((result) => {
        if (current) {
          setData(result);
          setPage(0);
        }
      })
      .catch((reason) => {
        if (current) setError(errorMessage(reason));
      })
      .finally(() => {
        if (current) setLoading(false);
      });
    return () => {
      current = false;
    };
  }, [name, account, request, attempt]);
  const chartPoints = useMemo(() => {
    if (range === "page") return pagePoints;
    if (range === "all" || !series.length) return series;
    const cutoff = Date.parse(series.at(-1)[0]) - Number(range) * 86400000;
    let start = 0, end = series.length;
    while (start < end) {
      const middle = Math.floor((start + end) / 2);
      if (Date.parse(series[middle][0]) < cutoff) start = middle + 1;
      else end = middle;
    }
    return series.slice(start);
  }, [range, series, pagePoints]);
  const span = series.length ? Date.parse(series.at(-1)[0]) - Date.parse(series[0][0]) : 0;
  const pagedChart = hasNewerPage || hasOlderPage;
  const selectedRange = range === "page" && !pagedChart ? "all" : range;
  const ranges = [
    ...(pagedChart ? [["page", hasNewerPage ? t("This page") : t("Recent")]] : []),
    ...[7, 30].filter(days => span > days * 86400000).map(days => [String(days), t("{count} days", { count: days })]),
    ["all", t("All")],
  ];
  const latest = chartPoints.at(-1)?.[2];
  const net = useMemo(() => chartPoints.reduce((total, point) => total + point[4], 0), [chartPoints]);
  const allBrawlers = data?.selected === "";
  const accounts = data ? [...new Set([...data.accounts, data.account])] : [];
  return (
    <Dialog title={t("Trophy history")} className="trophy-dialog" onClose={close}>
      {(accounts.length > 1 || !!data?.brawlers.length) && (
        <div className="tools trophy-toolbar">
          {accounts.length > 1 && (
            <Dropdown
              label={t("Player account")}
              value={data.account || "unassigned"}
              options={accounts.map((tag) => [tag || "unassigned", tag ? "#" + tag : t("Unassigned")])}
              onChange={(tag) => {
                if (tag === (data.account || "unassigned")) return;
                setLoading(true);
                setAccount(tag === "unassigned" ? "" : tag);
                setRange("page");
                setName(allBrawlers ? "" : null);
              }}
            />
          )}
          {!!data.brawlers.length && <Dropdown
            label={t("Brawler trophy history")}
            value={data.selected}
            options={[["", t("All brawlers")], ...brawlerOptions]}
            onChange={(next) => {
              if (next === data.selected) return;
              setLoading(true);
              setAccount(data.account);
              setName(next);
              setRange("page");
            }}
          />}
          {!loading && !error && ranges.length > 1 && (
            <div className="history-views trophy-range" role="group" aria-label={t("Chart range")}>
              {ranges.map(([key, label]) => (
                <Button key={key} size="sm" variant={selectedRange === key ? "secondary" : "ghost-muted"}
                  title={key === "7" || key === "30" ? t("{range} ending at the latest recorded match", { range: label }) : undefined}
                  aria-pressed={selectedRange === key} onClick={() => setRange(key)}>
                  {label}
                </Button>
              ))}
            </div>
          )}
        </div>
      )}
      <div className="trophy-overview">
        {!loading && !error && latest != null && (
          <div className="trophy-summary">
            <h3><strong>{formatNumber(latest)}</strong>{" "}
              <span>{allBrawlers ? t("tracked trophies") : hasNewerPage && range === "page" ? t("trophies at page end") : t("latest trophies")}</span>
            </h3>
            <dl>
              <div><dt>{t("Matches shown")}</dt><dd>{formatNumber(chartPoints.length)}</dd></div>
              <div><dt>{t("Net from matches")}</dt><dd>{signed(net)}</dd></div>
            </dl>
            {allBrawlers && <p>{t("Each brawler counts from its first recorded trophy result.")}</p>}
          </div>
        )}
        <div className="trophy-plot" aria-busy={loading}>
          {loading ? (
            <PanelState loading>{t("Loading trophy history…")}</PanelState>
          ) : error ? (
            <PanelState
              error
              action={
                <Button
                  variant="outline"
                  onClick={() => setAttempt((value) => value + 1)}
                >
                  {t("Retry")}
                </Button>
              }
            >
              {error}
            </PanelState>
          ) : chartPoints.length >= 2 ? (
            <>
              <h3 className="chart-heading">{t("Trophies by match")}</h3>
              <TrophyChart key={`${data.account}:${data.selected}:${range}:${range === "page" ? page : 0}`}
                points={chartPoints} allBrawlers={allBrawlers} />
            </>
          ) : (
            <PanelState>{chartPoints.length === 1 ? t("One match with a trophy result.") : t("No trophy results recorded.")}</PanelState>
          )}
        </div>
      </div>
      {!loading && !error && !!pagePoints.length && (
        <section className="trophy-matches">
          <div className="tools spread trophy-matches-heading">
            <h3>{t("Match results")}</h3>
            {pagedChart && (
              <nav className="tools" aria-label={t("Trophy history pages")}>
                <Button variant="outline" disabled={!hasOlderPage} onClick={() => setPage(page + 1)}>
                  {t("Older matches")}
                </Button>
                <Button variant="outline" disabled={!hasNewerPage} onClick={() => setPage(page - 1)}>
                  {t("Newer matches")}
                </Button>
              </nav>
            )}
          </div>
          <div className="trophy-readings">
            <table>
              <thead>
                <tr>
                  <th>{t("Match ended")}</th>
                  <th>{allBrawlers ? t("Tracked trophies") : t("Trophies")}</th>
                  <th>{t("Match change")}</th>
                  {allBrawlers && <th>{t("Brawlers tracked")}</th>}
                </tr>
              </thead>
              <tbody>
                {pagePoints.toReversed().map(([recorded, , trophies, count, delta], index) => (
                  <tr key={index}>
                    <td>{recordedTime(recorded)}</td>
                    <td>{formatNumber(trophies)}</td>
                    <td>{signed(delta)}</td>
                    {allBrawlers && <td>{formatNumber(count)}</td>}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      )}
    </Dialog>
  );
}
