import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowDownUp, Check, RefreshCw, Trophy, UserRound } from "lucide-react";
import { stringify } from "smol-toml";
import { Button } from "../ui/Button";
import { Dropdown } from "./dropdown";
import { errorMessage as message } from "./error-message";
import { brawlersByKey } from "./brawler-catalog";
import { playerTag, rosterKey, validGoal, validTag } from "../roster.cjs";
import { brawlerName, compare, dateFormat, formatNumber, t, tx } from "./i18n";

export function TrophyPush({
  request,
  parsed,
  applyQueue,
  undoQueue,
  active,
  onRoster,
  rosterOnly = false,
  onBack,
}) {
  const [ready, setReady] = useState(false);
  const [tag, setTag] = useState("");
  const [goal, setGoal] = useState("");
  const [snapshot, setSnapshot] = useState(null);
  const [hasKey, setHasKey] = useState(false);
  const [cached, setCached] = useState(false);
  const [error, setError] = useState("");
  const [operation, setOperation] = useState(null);
  const rosterRequest = useRef(0);
  useEffect(() => () => { ++rosterRequest.current; }, []);
  const busy = operation !== null;
  const [order, setOrder] = useState("highest");
  const fixedTag = rosterOnly ? playerTag(parsed.doc?.player_tag) : "";
  useEffect(() => {
    let disposed = false;
    request("pushSettings")
      .then((saved) => {
        if (disposed) return;
        setTag(fixedTag || saved.tag);
        setGoal(validGoal(saved.goal) ? String(saved.goal) : "");
        setOrder(saved.order);
        setHasKey(saved.hasKey);
        if (saved.snapshot) {
          setSnapshot(saved.snapshot);
          setCached(true);
        }
      })
      .catch((error) => {
        if (!disposed) setError(message(error));
      })
      .finally(() => {
        if (!disposed) setReady(true);
      });
    return () => {
      disposed = true;
    };
  }, [request, fixedTag]);
  const account = playerTag(tag);
  useEffect(() => {
    if (
      !ready ||
      operation === "load" ||
      snapshot?.tag === account ||
      !validTag(account)
    )
      return;
    let current = true;
    const generation = rosterRequest.current;
    const timer = setTimeout(async () => {
      try {
        const saved = await request("cachedRoster", { tag: account });
        if (current && generation === rosterRequest.current && saved) {
          setSnapshot(saved);
          setCached(true);
        }
      } catch (error) {
        if (current && generation === rosterRequest.current)
          setError(message(error));
      }
    }, 200);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [account, operation, ready, request, snapshot]);
  const target = Number(goal);
  const targetLabel = t("{count} trophies", { count: target });
  const preview =
    snapshot && snapshot.tag === account && validGoal(target) ? snapshot : null;
  const entries = useMemo(
    () =>
      preview
        ? preview.roster
            .filter(({ trophies }) => trophies < target)
            .sort(
              (a, b) =>
                (order === "name"
                  ? 0
                  : order === "highest"
                    ? b.trophies - a.trophies
                    : a.trophies - b.trophies) || compare(brawlerName(a.name), brawlerName(b.name)),
            )
        : [],
    [preview, target, order],
  );
  const applied = useMemo(() => {
    const queue = parsed.doc?.queue;
    if (!preview || queue?.length !== entries.length) return false;
    if (playerTag(parsed.doc.player_tag) !== preview.tag) return false;
    return entries.every(({ name }, index) => {
      const row = queue[index];
      return (
        rosterKey(row.brawler ?? "") === rosterKey(name) &&
        row.trophies === target &&
        !row.matches &&
        !row.wins
      );
    });
  }, [parsed, preview, entries, target]);
  function remember(settings) {
    request("savePushSettings", settings).catch((error) =>
      setError(message(error)),
    );
  }
  async function forgetKey() {
    setOperation("forget");
    setError("");
    try {
      await request("forgetPushKey");
      setHasKey(false);
    } catch (error) {
      setError(message(error));
    } finally {
      setOperation(null);
    }
  }
  async function load(event) {
    event.preventDefault();
    if (busy) return;
    const form = event.currentTarget;
    if (!validTag(account)) {
      setError(t("Enter the player tag from your Brawl Stars profile."));
      form.elements.tag.focus();
      return;
    }
    if (!rosterOnly && !validGoal(target)) {
      setError(t("Enter a whole number greater than zero for the trophy goal."));
      form.elements.goal.focus();
      return;
    }
    const requestId = ++rosterRequest.current;
    setOperation("load");
    setError("");
    const data = Object.fromEntries(new FormData(form));
    try {
      const result = await request("pushPreview", {
        ...data,
        goal: rosterOnly ? undefined : target,
      });
      if (rosterRequest.current !== requestId) return;
      setSnapshot(result);
      setTag("#" + result.tag);
      setHasKey(true);
      setCached(false);
      form.elements.token.value = "";
      onRoster(result);
    } catch (error) {
      if (rosterRequest.current !== requestId) return;
      if (snapshot) setCached(true);
      setError(message(error));
    } finally {
      if (rosterRequest.current === requestId) setOperation(null);
    }
  }
  function apply() {
    if (parsed.error || active || busy || !entries.length) return;
    const existing = new Map(
      (parsed.doc.queue ?? []).map((row) => [
        rosterKey(row.brawler || ""),
        row,
      ]),
    );
    const queue = entries.map(({ name }) => {
      const row = {
        ...existing.get(rosterKey(name)),
        brawler: name,
        trophies: target,
      };
      delete row.matches;
      delete row.wins;
      return row;
    });
    applyQueue(stringify({ ...parsed.doc, player_tag: preview.tag, queue }));
    onRoster(preview);
  }
  const undoButton = undoQueue && (
    <Button variant="outline" onClick={undoQueue} disabled={active || busy}>
      {t("Undo replacement")}
    </Button>
  );
  const player = snapshot?.tag === account ? snapshot : null;
  return (
    <section className={rosterOnly ? "page push-page roster-account-page" : "page push-page"}>
      {rosterOnly ? <header className="tools spread">
        <h1>{t("Brawl Stars roster")}</h1><Button variant="outline" onClick={onBack}>{t("Back to playstyles")}</Button>
      </header> : <h1>{t("Push all to")}</h1>}
      <form className="push-account" onSubmit={load}>
        <div className="push-account-heading">
          <UserRound size={18} aria-hidden="true" />
          <h2>{player?.name || t("Brawl Stars account")}</h2>
          {player && (cached || player.fetchedAt) && (
            <small>
              {(() => {
                const time = player.fetchedAt ? <time dateTime={player.fetchedAt}>
                  {dateFormat({
                    month: "short", day: "numeric", hour: "numeric", minute: "2-digit",
                  }).format(new Date(player.fetchedAt))}
                </time> : "";
                return cached ? tx("Last saved roster {time}", { time }) : tx("Updated {time}", { time });
              })()}
            </small>
          )}
        </div>
        <div className="push-inputs">
          <label>
            {t("Player tag")}
            <input
              name="tag"
              autoComplete="off"
              placeholder={t("#PLAYER")}
              value={tag}
              readOnly={Boolean(fixedTag)}
              required
              disabled={!ready || operation === "forget"}
              onChange={(event) => {
                const next = event.target.value;
                ++rosterRequest.current;
                setOperation(null);
                setError("");
                setTag(next);
                if (!rosterOnly) remember({ tag: next.trim() });
              }}
            />
          </label>
          <div className="push-key">
            <div className="push-key-label">
              <label htmlFor="push-api-key">{t("Brawl Stars API key")}</label>
              {hasKey && (
                <button type="button" disabled={busy} onClick={forgetKey} aria-label={t("Forget saved key")}>
                  {operation === "forget" ? t("Forgetting…") : t("Forget key")}
                </button>
              )}
            </div>
            <input
              id="push-api-key"
              name="token"
              type="password"
              autoComplete="off"
              placeholder={hasKey ? t("Use saved key") : undefined}
              required={!hasKey}
              disabled={!ready || busy}
            />
          </div>
          {!rosterOnly && <label>
            {t("Trophy target per brawler")}
            <input
              name="goal"
              type="number"
              min={1}
              placeholder={t("e.g. 1000")}
              step={1}
              required
              value={goal}
              onChange={(event) => {
                const next = event.target.value;
                setGoal(next);
                remember({ goal: Number(next) });
              }}
              disabled={!ready || busy}
            />
          </label>}
          <Button type="submit" variant={preview ? "outline" : "default"} disabled={!ready || busy}>
            {preview && <RefreshCw aria-hidden="true" />}
            {operation === "load" ? t("Loading roster…") : rosterOnly ? t("Load roster") : preview ? t("Refresh roster") : t("Preview queue")}
          </Button>
        </div>
        {error && <p className="error" role="alert">{error}</p>}
      </form>
      {!rosterOnly && preview && (
        <section className="push-preview" aria-label={t("Queue preview")}>
          <header className="push-preview-header">
            <div>
              <h2>{t("Queue preview")}</h2>
              <p>{entries.length
                ? t("{shown} of {count} owned brawlers below {target}.", { shown: formatNumber(entries.length), count: preview.roster.length, target: targetLabel })
                : t("Every owned brawler has reached {target}.", { target: targetLabel })}</p>
            </div>
            {!!entries.length && (
              <div className="tools">
                <Dropdown
                  label={t("Trophy run order")}
                  icon={ArrowDownUp}
                  value={order}
                  options={[
                    ["highest", t("Highest trophies first")],
                    ["lowest", t("Lowest trophies first")],
                    ["name", t("By name")],
                  ]}
                  onChange={(next) => {
                    setOrder(next);
                    remember({ order: next });
                  }}
                />
                {!applied && (
                  <Button onClick={apply} disabled={active || busy || !!parsed.error}>
                    {t("Replace current queue")}
                  </Button>
                )}
                {undoButton}
              </div>
            )}
          </header>
          {!!entries.length && (
            <>
              {parsed.error ? <p role="alert">{t("Fix the profile in Brawlers first.")}</p>
                : applied ? <p className="push-status" role="status"><Check size={15} />{t("Queue is up to date.")}</p>
                : active && <p role="status">{t("Stop the current session to replace the queue.")}</p>}
              <ol className="push-roster" aria-label={t("Brawlers in run order")}>
                {entries.map(({ name, trophies }, index) => {
                  const icon = brawlersByKey.get(rosterKey(name))?.icon;
                  return (
                    <li key={name}>
                      <small className="push-rank" aria-hidden="true">{index + 1}</small>
                      {icon
                        ? <img src={"brawlers/" + icon} width="36" height="36" alt="" loading="lazy" decoding="async" />
                        : <UserRound className="push-no-portrait" size={36} aria-hidden="true" />}
                      <span className="push-brawler">{brawlerName(name)}</span>
                      <span className="push-score" aria-label={t("{count} trophies", { count: trophies })}>
                        <Trophy aria-hidden="true" size={13} />{formatNumber(trophies)}
                      </span>
                    </li>
                  );
                })}
              </ol>
            </>
          )}
        </section>
      )}
      {!entries.length && undoButton}
    </section>
  );
}
