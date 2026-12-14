import React from "react";
import { Gamepad2 } from "lucide-react";
import { brawlersByKey } from "./brawler-catalog";
import { rosterKey } from "../roster.cjs";
import { recordedDuration, recordedTime } from "./history-time";
import { brawlerName, formatNumber, t, tx } from "./i18n";

export function BrawlerHistory({ groups }) {
  return (
    <ul className="history-brawlers" aria-label={t("Brawler statistics")}>
      {groups.map((group) => {
        const icon = brawlersByKey.get(rosterKey(group.name || ""))?.icon;
        const decided = group.wins + group.losses;
        const unknown = group.matches - decided - group.draws;
        const duration = recordedDuration(group.seconds);
        return (
          <li key={group.name}>
            <article aria-label={brawlerName(group.name) || t("Unknown brawler")}>
              <div className="history-brawler-name">
                {icon ? (
                  <img src={"brawlers/" + icon} alt="" loading="lazy" />
                ) : (
                  <Gamepad2 aria-hidden="true" />
                )}
                <h2>{brawlerName(group.name) || t("Unknown brawler")}</h2>
              </div>
              <dl>
                {[
                  [t("Matches"), formatNumber(group.matches)],
                  [t("Wins"), formatNumber(group.wins)],
                  [t("Losses"), formatNumber(group.losses)],
                  [
                    t("Win rate"),
                    decided
                      ? formatNumber(group.wins / decided, { style: "percent" })
                      : "—",
                  ],
                ].map(([label, value]) => (
                  <div key={label}>
                    <dt>{label}</dt>
                    <dd>{value}</dd>
                  </div>
                ))}
              </dl>
              <div className="history-brawler-meta">
                {group.draws > 0 && <span>{t("{count} draws", { count: group.draws })}</span>}
                {unknown > 0 && <span>{t("{count} unknown results", { count: unknown })}</span>}
                {duration && <span>{t("{duration} recorded", { duration })}</span>}
                <span>
                  {tx("Last played {time}", {
                    time: group.ended ? (
                      <time dateTime={group.ended}>
                        {recordedTime(group.ended)}
                      </time>
                    ) : (
                      "—"
                    ),
                  })}
                </span>
              </div>
            </article>
          </li>
        );
      })}
    </ul>
  );
}
