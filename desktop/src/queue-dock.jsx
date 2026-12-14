import React, { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDownUp,
  Check,
  ChevronLeft,
  ChevronRight,
  FolderOpen,
  Pencil,
  Trash2,
  UserRound,
} from "lucide-react";
import { brawlersByKey } from "./brawler-catalog";
import { queueMoveLimit, rosterKey } from "../roster.cjs";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/Popover";
import { useScrollEdges } from "./scroll-edges";
import { brawlerName, formatList, language, t } from "./i18n";

function revealEntry(viewport, entry) {
  const view = viewport.getBoundingClientRect();
  const card = entry.getBoundingClientRect();
  const padding = Number.parseFloat(getComputedStyle(viewport).scrollPaddingLeft) || 0;
  const gap = Math.min(padding, Math.max(0, (view.width - card.width) / 2));
  if (card.left < view.left + gap) {
    viewport.scrollBy({ left: card.left - view.left - gap, behavior: "instant" });
  } else if (card.right > view.right - gap) {
    viewport.scrollBy({ left: card.right - view.right + gap, behavior: "instant" });
  }
}

export function QueueDock({
  rows,
  editing,
  onEdit,
  onMove,
  onSort,
  onRemove,
  onClear,
  onLoad,
  onManage,
  active,
  progress,
  activeIndex,
  busy,
  issue,
}) {
  const scrollbar = useRef(null);
  const syncScrollbar = useCallback((offset, width, total) => {
    const bar = scrollbar.current;
    if (!bar || total <= width) return;
    bar.value = String(100 * offset / (total - width));
    bar.style.setProperty("--thumb-width", `${100 * width / total}%`);
  }, []);
  const [strip, edges] = useScrollEdges(rows.length, true, syncScrollbar);
  const dragged = useRef(null);
  const animation = useRef(null);
  const nextFocus = useRef(null);
  const load = useRef(null);
  const [drop, setDrop] = useState(null);
  const [confirm, setConfirm] = useState(false);
  const [sortOpen, setSortOpen] = useState(false);
  const locked = active || busy;
  const moveLimit = queueMoveLimit(rows);
  const movable = !!onMove && !locked && moveLimit > 1;
  function focusEntry(index) {
    const viewport = strip.current;
    const tile = viewport?.children[index];
    if (tile) {
      tile.querySelector(".queue-tile-main")?.focus({ preventScroll: true });
      revealEntry(viewport, tile);
    } else {
      load.current?.focus({ preventScroll: true });
    }
  }
  function handleEntryKey(event, index) {
    if (event.ctrlKey || event.metaKey || event.shiftKey) return;
    const offset = event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : 0;
    if (event.altKey) {
      if (!offset) return;
      event.preventDefault();
      const target = index + offset;
      if (!movable || index >= moveLimit || target < 0 || target >= moveLimit) return;
      nextFocus.current = target;
      onMove(index, target);
      return;
    }
    if (!offset && event.key !== "Home" && event.key !== "End") return;
    event.preventDefault();
    const target = offset
      ? Math.min(rows.length - 1, Math.max(0, index + offset))
      : event.key === "Home" ? 0 : rows.length - 1;
    focusEntry(target);
  }
  function stopScrolling() {
    if (animation.current !== null) cancelAnimationFrame(animation.current);
    animation.current = null;
  }
  function endDrag() {
    dragged.current = null;
    stopScrolling();
    setDrop(null);
  }
  useLayoutEffect(() => {
    endDrag();
    return stopScrolling;
  }, [movable, rows]);
  useLayoutEffect(() => {
    const viewport = strip.current;
    const tile = active ? viewport?.children[activeIndex] : null;
    if (tile) revealEntry(viewport, tile);
  }, [active, activeIndex, rows.length, strip]);
  useLayoutEffect(() => {
    const index = nextFocus.current;
    if (index === null) return;
    nextFocus.current = null;
    focusEntry(index);
  }, [rows]);
  function dropIndex(element) {
    const tile = element?.closest("[data-queue-index]");
    return tile?.parentElement === strip.current ? Number(tile.dataset.queueIndex) : null;
  }
  function markDrop(element) {
    const index = dropIndex(element);
    if (index !== null) {
      setDrop(index >= moveLimit || index === dragged.current?.index ? null : index);
    }
  }
  function scrollDuringDrag(drag, previousTime) {
    animation.current = requestAnimationFrame((now) => {
      animation.current = null;
      const viewport = strip.current;
      if (dragged.current !== drag || !drag.direction || !viewport) return;
      const before = viewport.scrollLeft;
      const distance = Math.max(1, Math.min(now - previousTime, 32));
      viewport.scrollBy({ left: drag.direction * distance, behavior: "instant" });
      markDrop(document.elementFromPoint(drag.x, drag.y));
      if (viewport.scrollLeft !== before) scrollDuringDrag(drag, now);
    });
  }
  function dragOver(event) {
    const drag = dragged.current;
    if (!movable || drag?.rows !== rows) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "move";
    const { left, right, width } = event.currentTarget.getBoundingClientRect();
    const edge = Math.min(96, width / 4);
    drag.x = event.clientX;
    drag.y = event.clientY;
    drag.direction = drag.x < left + edge ? -1 : drag.x > right - edge ? 1 : 0;
    markDrop(event.target);
    if (!drag.direction) stopScrolling();
    else if (animation.current === null) scrollDuringDrag(drag, performance.now());
  }
  function leaveStrip(event) {
    if (!dragged.current) return;
    const { top, bottom, left, right } = event.currentTarget.getBoundingClientRect();
    if (left <= event.clientX && event.clientX < right &&
        top <= event.clientY && event.clientY < bottom) return;
    stopScrolling();
    setDrop(null);
  }
  function dropEntry(event) {
    const drag = dragged.current;
    if (!movable || drag?.rows !== rows) return;
    event.preventDefault();
    const index = dropIndex(event.target) ?? drop;
    endDrag();
    if (index !== null && index < moveLimit) onMove(drag.index, index);
  }
  const locale = language();
  const tiles = useMemo(() => rows.map(row => {
    const brawler = row.brawler?.trim();
    const name = brawler ? brawlerName(brawler) : t("Current brawler");
    const icon = brawler && brawlersByKey.get(rosterKey(brawler))?.icon;
    const targets = formatList([
      row.matches > 0 && t("{count} matches", { count: row.matches }),
      row.wins > 0 && t("{count} wins", { count: row.wins }),
      row.trophies > 0 && (row.matches > 0 || row.wins > 0
        ? t("reach {count} trophies", { count: row.trophies })
        : t("Reach {count} trophies", { count: row.trophies })),
    ].filter(Boolean), "disjunction");
    return { name, icon, targets };
  }), [rows, locale]);
  function scroll(direction) {
    const viewport = strip.current;
    if (viewport) viewport.scrollBy({ left: direction * viewport.clientWidth });
  }
  return (
    <section className="queue-dock" aria-label={t("Run order")}>
      <div className="queue-dock-header">
        <h2>
          {t("Brawler queue")} <span>{rows.length}</span>
        </h2>
        {active && progress && (
          <span className="muted queue-progress">{progress}</span>
        )}
        <div className="tools">
          {!active && editing !== null && (
            <Button
              size="sm"
              variant="outline"
              className="queue-done"
              onClick={() => onEdit(null)}
            >
              <Check />
              {t("Done editing")}
            </Button>
          )}
          {!active && onSort && (
            <Popover open={sortOpen && !locked} onOpenChange={setSortOpen}>
              <PopoverTrigger
                render={<Button size="sm" variant="ghost-muted" className="queue-tool"
                  aria-label={t("Sort queue")} title={t("Sort queue")} />}
                disabled={locked}
              >
                <ArrowDownUp />
                <span>{t("Sort queue")}</span>
              </PopoverTrigger>
              <PopoverPopup aria-label={t("Sort queue by trophies")}>
                <div className="grid gap-1 p-1">
                  {[
                    [1, t("Lowest trophies first")],
                    [-1, t("Highest trophies first")],
                  ].map(([direction, label]) => (
                    <Button
                      key={direction}
                      size="sm"
                      variant="ghost"
                      className="justify-start"
                      onClick={() => {
                        onSort(direction);
                        setSortOpen(false);
                      }}
                    >
                      {label}
                    </Button>
                  ))}
                </div>
              </PopoverPopup>
            </Popover>
          )}
          {!active && (
            <Button
              ref={load}
              className="queue-tool"
              title={t("Load queue")}
              aria-label={t("Load queue")}
              size="sm"
              variant="ghost-muted"
              onClick={onLoad}
              disabled={locked}
            >
              <FolderOpen />
              <span>{t("Load queue")}</span>
            </Button>
          )}
          {onManage && (
            <Button size="sm" variant="ghost-muted" onClick={onManage}>
              {t("Open Brawlers")}
            </Button>
          )}
          {!active && onClear && (
            <Button
              size="sm"
              variant="ghost-muted"
              onClick={() => setConfirm(true)}
              disabled={locked || !rows.length}
            >
              {t("Clear queue")}
            </Button>
          )}
          {(edges.start || edges.end) && (
            <>
              <Button
                size="icon-sm"
                variant="ghost-muted"
                aria-label={t("Scroll queue left")}
                disabled={!edges.start}
                onClick={() => scroll(-1)}
              >
                <ChevronLeft />
              </Button>
              <Button
                size="icon-sm"
                variant="ghost-muted"
                aria-label={t("Scroll queue right")}
                disabled={!edges.end}
                onClick={() => scroll(1)}
              >
                <ChevronRight />
              </Button>
            </>
          )}
        </div>
      </div>
      <input
        ref={scrollbar}
        className="queue-scrollbar"
        type="range"
        min="0"
        max="100"
        step="any"
        defaultValue="0"
        aria-label={t("Scroll brawler queue")}
        hidden={!edges.start && !edges.end}
        onInput={(event) => {
          const viewport = strip.current;
          if (viewport) viewport.scrollTo({
            left: event.currentTarget.valueAsNumber / 100 * (viewport.scrollWidth - viewport.clientWidth),
            behavior: "instant",
          });
        }}
      />
      {!!rows.length && (
        <ol
          className="queue-strip overflow-fade"
          ref={strip}
          data-overflow-start={edges.start}
          data-overflow-end={edges.end}
          aria-label={t("Queued brawlers")}
          onDragEnter={dragOver}
          onDragOver={dragOver}
          onDragLeave={leaveStrip}
          onDrop={dropEntry}
        >
          {tiles.map(({ name, icon, targets }, index) => {
            return (
              <li
                key={index}
                className="queue-tile"
                data-queue-index={index}
                data-selected={index === editing}
                data-current={active && index === activeIndex}
                data-drop={index === drop ? (dragged.current?.index < index ? "after" : "before") : undefined}
                aria-current={active && index === activeIndex ? "step" : undefined}
                draggable={movable && index < moveLimit}
                onDragStart={(event) => {
                  if (!movable || index >= moveLimit) {
                    event.preventDefault();
                    return;
                  }
                  dragged.current = { index, rows, direction: 0 };
                  event.dataTransfer.setData("application/x-alyp-queue-position", String(index));
                  event.dataTransfer.effectAllowed = "move";
                }}
                onDragEnd={endDrag}
              >
                <button
                  type="button"
                  className="queue-tile-main"
                  id={"queue-entry-" + index}
                  disabled={locked}
                  aria-label={
                    index === editing
                      ? t("Finish editing queue entry {position}: {brawler}", { position: index + 1, brawler: name })
                      : t("Edit queue entry {position}: {brawler}", { position: index + 1, brawler: name })
                  }
                  aria-describedby={"queue-target-" + index}
                  aria-keyshortcuts={locked ? undefined : movable && index < moveLimit
                    ? "ArrowLeft ArrowRight Home End Alt+ArrowLeft Alt+ArrowRight"
                    : "ArrowLeft ArrowRight Home End"}
                  onClick={() => onEdit(index === editing ? null : index)}
                  onKeyDown={(event) => handleEntryKey(event, index)}
                >
                  <span className="queue-order">{index + 1}</span>
                  {icon ? (
                    <img src={"brawlers/" + icon} alt="" draggable={false} loading="lazy" decoding="async" />
                  ) : (
                    <UserRound className="queue-avatar" />
                  )}
                  <span className="queue-tile-text">
                    <strong title={name}>{name}</strong>
                    <small id={"queue-target-" + index} title={targets || undefined}>{targets || (index === tiles.length - 1 ? t("No limit") : t("Set a target"))}</small>
                  </span>
                  {!locked &&
                    (index === editing ? (
                      <Check className="queue-pencil" size={13} />
                    ) : (
                      <Pencil className="queue-pencil" size={13} />
                    ))}
                </button>
                {onRemove && !locked && (
                  <button
                    type="button"
                    className="queue-remove"
                    aria-label={t("Remove queue entry {position}: {brawler}", { position: index + 1, brawler: name })}
                    onClick={() => {
                      nextFocus.current = Math.min(index, rows.length - 2);
                      onRemove(index);
                    }}
                  >
                    <Trash2 size={15} aria-hidden="true" />
                  </button>
                )}
              </li>
            );
          })}
        </ol>
      )}
      {issue ? (
        <p className="queue-message" role="status">
          {issue}
        </p>
      ) : (
        !rows.length && (
          <p className="queue-message">{t("Choose a brawler to build the queue.")}</p>
        )
      )}
      {confirm && (
        <Dialog
          title={t("Clear queue?")}
          className="queue-confirm"
          onClose={() => setConfirm(false)}
        >
          <p>
            {t("This removes all {count} entries from the current profile.", { count: rows.length })}
          </p>
          <div className="tools">
            <Button variant="outline" onClick={() => setConfirm(false)}>
              {t("Cancel")}
            </Button>
            <Button
              variant="destructive"
              disabled={locked}
              onClick={() => {
                onClear();
                setConfirm(false);
              }}
            >
              {t("Clear queue")}
            </Button>
          </div>
        </Dialog>
      )}
    </section>
  );
}
