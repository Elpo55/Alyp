import React from "react";
import { stringify } from "smol-toml";
import { Check, ChevronLeft, ChevronRight, Import, UserRound } from "lucide-react";
import { Button } from "../ui/Button";
import { SearchField } from "../ui/SearchField";
import { Dropdown } from "./dropdown";
import { Checkbox } from "../ui/Checkbox";
import { Disclosure } from "./disclosure";

import { NumberSetting } from "./number-setting";
import { performanceMode, performanceModes, performanceSettings } from "./performance";
import { useScrollEdges } from "./scroll-edges";
import { customActions } from "./profile";
import { assignedStyle, assignStyle, styleName, styleOptions, styleRules, withStyleRules } from "./playstyle-rules";
import { brawlersByKey } from "./brawler-catalog";
import { rosterKey } from "../roster.cjs";
import { IconButton } from "../ui/IconButton";
import { brawlerName, compare, formatNumber, language, msg, t } from "./i18n";

const modeLabels = {
  "Power saver": msg("Power saver"),
  Balanced: msg("Balanced@@performance"),
  "High FPS": msg("High FPS"),
  Custom: msg("Custom@@performance"),
};
const modeLabel = name => modeLabels[name] ? t(modeLabels[name]) : name;

const gamePackages = [
  ["com.supercell.brawlstars", "Brawl Stars"],
  ["bsd.suitcase.release", "Brawl Stars (BSD)"],
];

const providers = [
  ["auto", msg("Automatic")],
  ["cpu", "CPU"],
  ["dml", "DirectML"],
  ["cuda", "CUDA"],
  ["coreml", "Core ML"],
  ["rocm", "ROCm"],
  ["migraphx", "MIGraphX"],
];

export function SettingsContent({ children }) {
  const [viewport, edges] = useScrollEdges();
  return (
    <div
      className="settings-content overflow-fade"
      ref={viewport}
      data-overflow-start={edges.start}
      data-overflow-end={edges.end}
    >
      {children}
    </div>
  );
}

function PerformanceModes({ doc, apply, busy }) {
  const [previous, setPrevious] = React.useState(null);
  const mode = performanceMode(doc);
  const settings = performanceSettings(doc);
  const limit = settings.capture_max_dimension;
  const video = doc.capture !== "snapshot";
  return (
    <div className="performance-modes">
      <div className="tools spread">
        <h2>{t("Performance")}</h2>
        <div className="tools">
          {mode === "Custom" && <span className="muted">{modeLabel("Custom")}</span>}
          {previous?.mode === mode && (
            <Button size="sm" variant="ghost-muted" disabled={busy}
              onClick={() => { apply(previous.settings); setPrevious(null); }}>
              {t("Undo preset")}
            </Button>
          )}
        </div>
      </div>
      <div className="performance-switch" role="group" aria-label={t("Performance preset")}>
        {Object.entries(performanceModes).map(([name, values]) => (
          <Button
            key={name}
            variant="ghost-muted"
            aria-pressed={name === mode}
            disabled={busy}
            onClick={() => {
              if (name === mode) return;
              setPrevious({ mode: name, settings });
              apply(values);
            }}
          >
            {modeLabel(name)}
          </Button>
        ))}
      </div>
      <dl className="performance-budget" aria-label={t("Next session limits")}>
        <div><dt>{t("Combat")}</dt><dd>{settings.combat_fps} FPS</dd></div>
        <div><dt>{t("Menus")}</dt><dd>{settings.menu_fps} FPS</dd></div>
        <div><dt>{t("CPU threads")}</dt><dd>{settings.threads}</dd></div>
        <div><dt>{video ? t("Video size") : t("Snapshots")}</dt>
          <dd>{video && limit ? t("Up to {size} px", { size: formatNumber(limit) }) : t("Device resolution")}</dd>
        </div>
      </dl>
    </div>
  );
}

export function SettingsPanel({
  parsed,
  setProfile,
  calibrate,
  repair,
  busy,
  save,
  saved,
  name,
  request,
}) {
  const [installed, setInstalled] = React.useState(null);
  const [deviceError, setDeviceError] = React.useState(false);
  const [probe, setProbe] = React.useState(0);
  React.useEffect(() => {
    let active = true;
    request("inferenceDevices").then(
      (devices) => { if (active) setInstalled(devices); },
      () => { if (active) setDeviceError(true); },
    );
    return () => { active = false; };
  }, [request, probe]);
  const { doc, error } = parsed;
  if (error)
    return (
      <section className="box settings-card">
        <h2>{t("Profile needs attention")}</h2>
        <p role="alert">{error}</p>
        <Button variant="outline" onClick={repair}>
          {t("Edit TOML source")}
        </Button>
      </section>
    );

  const gamePackage = doc.package ?? gamePackages[0][0];
  const packages = gamePackages.some(([id]) => id === gamePackage)
    ? gamePackages : [...gamePackages, [gamePackage, gamePackage]];

  function update(key, value) {
    setProfile(stringify({ ...doc, [key]: value }));
  }
  const number = (key, label, initial, constraints) => (
    <NumberSetting
      key={key}
      label={label}
      value={doc[key] ?? initial}
      onChange={(value) => update(key, value)}
      {...constraints}
    />
  );

  return (
    <div className="device-settings">
      <div className="tools spread">
        <span className="muted settings-profile-name">{name}</span>
        <div className="tools">
          <span className="muted settings-target">{t("Applies next session")}</span>
          {saved && <span className="hint" role="status">{t("Saved")}</span>}
          <Button disabled={busy} onClick={save}>{t("Save")}</Button>
        </div>
      </div>
      <section className="box settings-card">
        <PerformanceModes doc={doc} busy={busy} apply={values => setProfile(stringify({ ...doc, ...values }))} />
        <div className="fields">
          <label>
            {t("Inference device")}
            <Dropdown
              label={t("Inference device")}
              value={doc.provider ?? "auto"}
              onChange={(value) => update("provider", value)}
              options={[
                ...providers.filter(([key]) =>
                  key === "auto" || key === "cpu" || installed?.includes(key) || key === doc.provider
                ).map(([key, label]) =>
                  installed && key !== "auto" && !installed.includes(key)
                    ? [key, t("{device} (unavailable)", { device: t(label) }), true]
                    : [key, t(label)]
                ),
                ...(!installed && !deviceError ? [["checking", t("Checking GPUs…"), true]] : []),
              ]}
            />
          </label>
          <label>
            {t("Capture")}
            <Dropdown
              label={t("Capture")}
              value={doc.capture ?? "auto"}
              onChange={(value) => update("capture", value)}
              options={[
                ["auto", t("Automatic")],
                ["video", t("H.264 video")],
                ["snapshot", t("PNG snapshots")],
              ]}
            />
          </label>
          <label>
            {t("Input")}
            <Dropdown
              label={t("Input")}
              value={doc.input ?? "auto"}
              onChange={(value) => update("input", value)}
              options={[
                ["auto", t("Automatic")],
                ["bridge", t("Multitouch")],
                ["shell", t("ADB gestures")],
              ]}
            />
          </label>
        </div>
        {deviceError && (
          <div className="tools field-error" role="status">
            {t("Could not detect GPU support.")}
            <Button size="sm" variant="outline" onClick={() => {
              setDeviceError(false);
              setProbe(count => count + 1);
            }}>{t("Retry")}</Button>
          </div>
        )}
        <Disclosure title={t("Advanced performance")}>
          {((doc.provider ?? "auto") === "auto"
            ? installed?.some(key => key === "cuda" || key === "dml")
            : ["cuda", "dml"].includes(doc.provider)) && (
            <label className="checkbox-label">
              <Checkbox checked={doc.gpu_fp16 === true}
                onCheckedChange={(checked) => update("gpu_fp16", checked)} />
              {t("Use FP16 for entity and objective detection")}
            </label>
          )}
          <label className="checkbox-label">
            <Checkbox
              checked={doc.low_memory_cpu === true}
              onCheckedChange={(checked) => update("low_memory_cpu", checked)}
            />
            {t("Use less memory during CPU inference")}
          </label>
          <p className="hint">
            {t("Releases idle models between matches. The first menu read after combat can take longer.")}
          </p>
          <div className="fields">
            {number("threads", t("CPU inference threads"), 4, { min: 1, max: 32 })}
            {number("combat_fps", t("Combat FPS"), 20, { min: 1, max: 60 })}
            {number("menu_fps", t("Menu FPS"), 4, { min: 1, max: 10 })}
            {number("ocr_threads", t("Menu OCR threads"), 2, { min: 1, max: 3 })}
            {number("confidence", t("Detection confidence"), 0.7, {
              min: 0.01,
              max: 0.99,
              step: 0.01,
            })}
            {number("max_frame_age", t("Maximum frame age (s)"), 0.7, {
              min: 0.05,
              max: 5,
              step: 0.05,
            })}
            {number("capture_max_dimension", t("Video long edge"), 0, {
              minNonzero: 320,
              max: 8192,
            })}
            {number("capture_bitrate", t("Bitrate (bits/s)"), 6000000, {
              min: 250000,
              max: 64000000,
            })}
            {number("reconnect_seconds", t("ADB reconnect timeout (s)"), 30, {
              max: 120,
            })}
            <label>
              {t("Game app")}
              <Dropdown
                label={t("Game app")}
                value={gamePackage}
                onChange={(value) => update("package", value)}
                options={packages}
              />
            </label>
          </div>
          <p className="hint">
            {t("Use zero to start video at the device resolution. PNG captures use the full device resolution.")}
          </p>
        </Disclosure>
      </section>
      <div className="settings-pair">
        <section className="box settings-card session-settings">
          <h2>{t("Session")}</h2>
          <div className="fields">
            {number("minutes", t("Session limit (minutes)"), 0, { step: "any" })}
            <label>
              {t("Profile player tag")}
              <input
                key={doc.player_tag ?? ""}
                defaultValue={doc.player_tag ?? ""}
                placeholder={t("Optional")}
                maxLength={21}
                pattern="#?[0289PpYyLlQqGgRrJjCcUuVv]{3,20}"
                onBlur={(event) => {
                  const input = event.currentTarget;
                  if (input.reportValidity()) {
                    const tag = input.value.replace(/^#/, "").toUpperCase();
                    if (tag !== (doc.player_tag ?? "")) update("player_tag", tag);
                  }
                }}
              />
            </label>
            {number("frozen_screen_restart", t("Restart if frozen (s)"), 60, { max: 86400 })}
            {number("no_detections_restart", t("Restart if no player (s)"), 300, { max: 86400 })}
          </div>
          <p className="hint">
            {t("Set any timer to zero to disable it.")}
          </p>
          <div className="form-stack">
            {[
              ["resume_queue", t("Resume unfinished queue on this device")],
              ["play_again_on_win", t("Play again after a win")],
              ["press_showdown_exit", t("Exit Showdown after elimination"), true],
              ["recover_game", t("Open the game if it isn’t running")],
              ["notify_goals", t("Desktop notifications for completed goals")],
            ].map(([key, label, initial = false]) => (
              <label key={key} className="checkbox-label">
                <Checkbox
                  checked={doc[key] ?? initial}
                  onCheckedChange={(checked) => update(key, checked)}
                />
                {label}
              </label>
            ))}
          </div>
        </section>
        <section
          className="box settings-card"
          aria-labelledby="device-calibration-title"
        >
          <h2 id="device-calibration-title">{t("Calibration")}</h2>
          <Button variant="outline" onClick={calibrate}>
            {t("Calibrate touch controls")}
          </Button>
          <fieldset className="trophy-region">
            <legend>{t("Trophy counter region")}</legend>
            <p className="hint">
              {t("Bounds in percent of the calibrated game area. Enclose only the selected brawler's trophy count in the lobby.")}
            </p>
            <div className="fields">
              {[t("Left"), t("Top"), t("Right"), t("Bottom")].map(
                (label, index, labels) => {
                  const bounds = doc.trophy_region ?? [0.36, 0.1, 0.64, 0.33];
                  const isStart = index < 2;
                  const opposite = isStart ? index + 2 : index - 2;
                  return (
                    <NumberSetting
                      key={label}
                      label={t("{side} (%)", { side: label })}
                      max={100}
                      value={Math.round(bounds[index] * 100)}
                      validate={(value) => {
                        const bound = value / 100;
                        if (
                          isStart
                            ? bound >= bounds[opposite]
                            : bound <= bounds[opposite]
                        )
                          return isStart
                            ? t("{side} must be less than {other}.", { side: label, other: labels[opposite].toLocaleLowerCase(language()) })
                            : t("{side} must be greater than {other}.", { side: label, other: labels[opposite].toLocaleLowerCase(language()) });
                      }}
                      onChange={(value) =>
                        update(
                          "trophy_region",
                          bounds.map((coordinate, i) =>
                            i === index ? value / 100 : coordinate,
                          ),
                        )
                      }
                    />
                  );
                },
              )}
            </div>
          </fieldset>
        </section>
      </div>
      <section className="box settings-card">
        <h2>{t("Diagnostics")}</h2>
        <label className="checkbox-label">
          <Checkbox
            aria-label={t("Record diagnostic trace")}
            checked={doc.record_trace === true}
            onCheckedChange={(checked) => update("record_trace", checked)}
          />
          {t("Record diagnostic trace")}
        </label>
        {doc.record_trace && (
          <>
            <p className="hint">
              {t("Records sampled frames and input locally. Uses extra CPU and disk space.")}
            </p>
            <div className="fields">
              {number("record_fps", t("Recorded frames per second"), 2, {
                min: 1,
                max: 10,
              })}
              {number("record_limit_mb", t("Recording limit (MB)"), 128, {
                min: 16,
                max: 1024,
              })}
            </div>
          </>
        )}
      </section>
    </div>
  );
}

const styles = [
  [
    "balanced",
    msg("Balanced"),
    msg("Approach enemies, collect objectives and retreat from nearby threats."),
  ],
  [
    "support",
    msg("Support"),
    msg("Stay close to allies while collecting objectives and firing at visible targets."),
  ],
  [
    "survive",
    msg("Survival"),
    msg("Keep distance from enemies and prioritize reachable objectives."),
  ],
];

function RosterStyles({ stats, rules, library, disabled, openRoster, onChange }) {
  const [query, setQuery] = React.useState("");
  const [overridesOnly, setOverridesOnly] = React.useState(false);
  const [page, setPage] = React.useState(0);
  const rows = React.useMemo(() => [...stats.values()].sort((a, b) => compare(brawlerName(a.name), brawlerName(b.name))), [stats]);
  const overrides = rows.filter(row => assignedStyle(rules.overrides, row.name));
  const roster = overridesOnly ? overrides : rows;
  const search = rosterKey(query);
  const filtered = search
    ? roster.filter(row => rosterKey(row.name).includes(search) || rosterKey(brawlerName(row.name)).includes(search))
    : roster;
  const pageSize = 12;
  const last = Math.max(0, Math.ceil(filtered.length / pageSize) - 1);
  const current = Math.min(page, last);
  const start = current * pageSize;
  const options = [["", t("Default ({playstyle})", { playstyle: styleName(rules.base) })], ...styleOptions(library)];
  return (
    <section className="style-assignments" aria-labelledby="roster-styles-heading">
      <header className="tools spread">
        <h2 id="roster-styles-heading">{t("Brawler playstyles")}</h2>
        {rows.length > 0 && <div className="tools">
          {(overrides.length > 0 || overridesOnly) && (
            <Button size="sm" variant={overridesOnly ? "secondary" : "ghost-muted"}
              aria-pressed={overridesOnly}
              onClick={() => { setOverridesOnly(!overridesOnly); setPage(0); }}>
              {t("Overrides ({count})", { count: overrides.length })}
            </Button>
          )}
          <SearchField label={t("Search owned brawlers")} placeholder={t("Search brawlers")}
            value={query} onChange={value => { setQuery(value); setPage(0); }} />
          <Button size="sm" variant="outline" onClick={openRoster}>{t("Refresh roster")}</Button>
        </div>}
      </header>
      {!rows.length ? <div className="tools">
        <p>{t("Load your Brawl Stars roster to set individual playstyles.")}</p>
        <Button variant="outline" onClick={openRoster}>{t("Load roster")}</Button>
      </div> : !filtered.length ? <div className="tools">
        <p>{overridesOnly && !overrides.length ? t("All brawlers use the default playstyle.") : t("No matching brawlers.")}</p>
        <Button size="sm" variant="ghost-muted" onClick={() => {
          setOverridesOnly(false);
          setQuery("");
          setPage(0);
        }}>{t("Show all")}</Button>
      </div> : (
        <>
          <ul className="style-entries">
            {filtered.slice(start, start + pageSize).map(({ name }) => {
              const key = rosterKey(name);
              const icon = brawlersByKey.get(key)?.icon;
              return (
                <li key={key}>
                  {icon ? <img src={"brawlers/" + icon} alt="" width="34" height="34" /> : <UserRound size={28} aria-hidden="true" />}
                  <span className="style-entry-name">{brawlerName(name)}</span>
                  <Dropdown label={t("Playstyle for {brawler}", { brawler: brawlerName(name) })} options={options}
                    value={assignedStyle(rules.overrides, name) ?? ""} disabled={disabled}
                    onChange={value => onChange(name, value)} />
                </li>
              );
            })}
          </ul>
          {last > 0 && <nav className="tools roster-style-pages" aria-label={t("Brawler pages")}>
            <span aria-live="polite">{t("{first}–{last} of {total}", { first: start + 1, last: Math.min(start + pageSize, filtered.length), total: filtered.length })}</span>
            <IconButton icon={ChevronLeft} label={t("Previous brawlers")} disabled={!current} onClick={() => setPage(current - 1)} />
            <IconButton icon={ChevronRight} label={t("Next brawlers")} disabled={current === last} onClick={() => setPage(current + 1)} />
          </nav>}
        </>
      )}
    </section>
  );
}

export function Playstyles({ parsed, stats, openRoster, setProfile, active, busy, task, importStyle }) {
  const { doc, error } = parsed;
  const rules = styleRules(doc ?? {});
  const priorities = doc?.custom_priorities ?? customActions.map(([action]) => action);
  const holdIndex = priorities.indexOf("hold");
  function applyButton(key) {
    const applied = rules.base === key;
    return (
      <Button variant={applied ? "ghost" : "outline"} size="sm" className={applied ? "style-applied" : undefined}
        disabled={applied || active || busy}
        onClick={() => setProfile(stringify(withStyleRules(doc, key, rules.overrides)))}>
        {applied && <Check aria-hidden="true" />}{applied ? t("Default playstyle") : t("Set as default")}
      </Button>
    );
  }
  return (
    <section className="page playstyles-page">
      <div className="tools spread">
        <h1>{t("Playstyles")}</h1>
        <Button variant="outline" disabled={active || busy || !!error} onClick={() => task(async () => {
          const selected = await importStyle();
          if (!selected) return;
          const library = doc.pyla_styles ?? {};
          if (Object.hasOwn(library, selected.name)) throw new Error(t("A playstyle with this name already exists."));
          if (Object.keys(library).length >= 32) throw new Error(t("Remove a playstyle before importing another."));
          const next = stringify({ ...doc, pyla_styles: { ...library, [selected.name]: selected.code } });
          if (new TextEncoder().encode(next).length > 1024 * 1024) throw new Error(t("This profile is too large to save."));
          setProfile(next);
        })}><Import aria-hidden="true" />{t("Import .pyla")}</Button>
      </div>
      {error ? (
        <p role="alert">{error}</p>
      ) : (
        <>
          {active && <p role="status">{t("Stop the session to change playstyles.")}</p>}
          <div className="style-layout">
            <section className="style-library" aria-label={t("Default playstyle")}>
              {[...styles, ...Object.keys(doc.pyla_styles ?? {}).map(name => ['pyla:' + name, name])].map(([key, title, description]) => (
                <article className="style-row" key={key}>
                  <div className="style-description">
                    <h2>{key.startsWith("pyla:") ? title : t(title)}</h2>
                    <p>{description ? t(description) : t("Imported playstyle")}</p>
                  </div>
                  <div className="tools playstyle-actions">
                    {applyButton(key)}
                    {key.startsWith("pyla:") && (
                      <Button variant="ghost" disabled={active || busy || rules.base === key || Object.values(rules.overrides).includes(key) || doc.queue?.some(row => row.style === key)}
                        title={t("Only unused playstyles can be removed")} onClick={() => {
                          const library = { ...doc.pyla_styles };
                          delete library[title];
                          setProfile(stringify({ ...doc, pyla_styles: library }));
                        }}>{t("Remove")}</Button>
                    )}
                  </div>
                </article>
              ))}
            </section>
            <article className="custom-playstyle">
              <h2>{t("Custom@@playstyle")}</h2>
              <p>{t("Try actions from top to bottom. Hold position ends the sequence.")}</p>
              <ol className="style-priorities" aria-label={t("Movement priorities")}>
                {priorities.map((action, index) => (
                  <li key={index}>
                    <span className="priority-number" aria-hidden="true">{index + 1}</span>
                    <Dropdown label={index > holdIndex
                      ? t("Priority {position} (skipped after Hold position)", { position: index + 1 })
                      : t("Priority {position}", { position: index + 1 })}
                      options={customActions.map(([value, label]) => [value, t(label)])} value={action} disabled={active || busy}
                      onChange={next => {
                        const order = [...priorities];
                        order[order.indexOf(next)] = action;
                        order[index] = next;
                        setProfile(stringify({ ...doc, custom_priorities: order }));
                      }} />
                    {index > holdIndex && <small>{t("Skipped")}</small>}
                  </li>
                ))}
              </ol>
              {applyButton("custom")}
            </article>
          </div>
          <RosterStyles stats={stats} rules={rules} library={doc.pyla_styles} disabled={active || busy} openRoster={openRoster}
            onChange={(name, style) => setProfile(stringify(assignStyle(doc, name, style)))} />
        </>
      )}
    </section>
  );
}
