import { memo } from "react";
import { Trophy } from "lucide-react";
import { brawlersByKey } from "./brawler-catalog";
import { DashboardGreeting } from "./display-name";
import { entryStyle, styleName } from "./playstyle-rules";
import { rosterKey } from "../roster.cjs";

const number = new Intl.NumberFormat("en-US");

const wallpaperWidths = {
  amber: 3272, christmas: 2880, dark: 2912, ember: 2912,
  forest: 2944, light: 2944, ocean: 2912, plum: 2944,
};

const Wallpaper = memo(function Wallpaper({ theme }) {
  if (!theme) return null;
  const file = theme + ".webp";
  const sizes = theme === "christmas" ? "max(100vw, 178vh)" : `min(100vw, 181vh, ${wallpaperWidths[theme]}px)`;
  return (
    <picture aria-hidden="true">
      <img
        alt=""
        draggable={false}
        sizes={sizes}
        srcSet={`wallpapers/compact/${file} 1440w, wallpapers/full-hd/${file} 1920w, wallpapers/${file} ${wallpaperWidths[theme]}w`}
        src={`wallpapers/${file}`}
      />
    </picture>
  );
});

function Counter({ label, current, target }) {
  return (
    <div>
      <dt>{label}</dt>
      <dd>
        {current == null ? "—" : number.format(current)}
        {target > 0 && <span> / {number.format(target)}</span>}
      </dd>
      {target > 0 && current != null && (
        <progress value={Math.min(current, target)} max={target} aria-label={label} />
      )}
    </div>
  );
}

export function DashboardBanner({ theme, displayName, entry, status }) {
  const live = status.active && entry && status.matches != null;
  return (
    <div className="dashboard-banner" data-running={status.active || undefined}>
      <Wallpaper theme={theme} />
      {live ? (
        <div className="session-score">
          <dl>
            <dt>Current entry</dt>
            <dd><h1>{entry.brawler || "Current brawler"}</h1></dd>
          </dl>
          <dl aria-label="Entry progress" className="session-counts">
            {(entry.trophies > 0 || status.trophies != null) &&
              <Counter label="Trophies" current={status.trophies} target={entry.trophies} />}
            <Counter label="Matches" current={status.matches} target={entry.matches} />
            <Counter label="Wins" current={status.wins} target={entry.wins} />
          </dl>
        </div>
      ) : <DashboardGreeting name={displayName} />}
    </div>
  );
}

export function QueueSummary({ queue, entry, status, profile, stats, gameMode }) {
  const live = status.active && entry && status.matches != null;
  const index = status.queue_index ?? 0;
  const next = live ? queue[index + 1] : entry;
  const portrait = next?.brawler && brawlersByKey.get(rosterKey(next.brawler))?.icon;
  const saved = !status.active && entry?.brawler ? stats.get(rosterKey(entry.brawler))?.trophies : null;
  const currentOnly = queue.length === 1 && !queue[0].brawler;
  return (
    <dl className="dashboard-queue" aria-label="Queue summary">
      {next && (
        <div className="dashboard-brawler">
          <dt>{status.active && !live ? "Current entry" : "Up next"}</dt>
          <dd>
            {portrait && <img src={"brawlers/" + portrait} alt="" width="44" height="44" />}
            {next.brawler || "Current in-game brawler"}
          </dd>
        </div>
      )}
      {!status.active && entry?.trophies > 0 && (
        <div className="dashboard-goal">
          <dt>{saved != null ? "Saved trophies / target" : "Trophy target"}</dt>
          <dd>
            <Trophy aria-hidden="true" size={15} />
            {saved != null && <span>{number.format(saved)} / </span>}
            {number.format(entry.trophies)}
          </dd>
        </div>
      )}
      {!currentOnly && queue.length > 0 && <div>
        <dt>Run order</dt>
        <dd>{live ? `${index + 1} of ${queue.length}` : `${queue.length} ${queue.length === 1 ? "brawler" : "brawlers"} queued`}</dd>
      </div>}
      {entry && (
        <div>
          <dt>{live && next ? "Current playstyle" : "Playstyle"}</dt>
          <dd>{styleName(entryStyle(status.active && status.queue ? null : profile, entry))}</dd>
        </div>
      )}
      {gameMode && (
        <div>
          <dt>Game mode</dt>
          <dd>{gameMode}</dd>
        </div>
      )}
    </dl>
  );
}
