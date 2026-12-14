import React from "react";

import { parse, stringify } from "smol-toml";

import {
  ArrowDown,
  ArrowUp,
  FolderOpen,
  Plus,
  Save,
  Trash2,
  X,
} from "lucide-react";

import { brawlersByKey, canonicalBrawler } from "./brawler-catalog";
import { assignedStyle, assignStyle, styleName, styleOptions, styleRules, withStyleRules } from "./playstyle-rules";
import { BrawlerPicker } from "./brawler-picker";
import { useScrollEdges } from "./scroll-edges";

import { Button } from "../ui/Button";
import { Dropdown } from "./dropdown";
import { Checkbox } from "../ui/Checkbox";
import { Disclosure } from "./disclosure";
import { NumberSetting } from "./number-setting";
import { hasQueueTarget, playerTag, queueMoveLimit, rosterKey, validTag } from "../roster.cjs";
import { brawlerName, msg, t } from "./i18n";

const trioShowdown = "trio_showdown";
const defaultAbilities = ["super", "gadget", "hypercharge"];
const defaultEntry = {
  brawler: "", style: "balanced", matches: 0, wins: 0, trophies: 0,
  reach: 0.43, super_reach: 0.43, retreat_range: 0, projectile_speed: 0, hold_seconds: 0,
  lob: false, super_lob: false, manual_selection: false, abilities: defaultAbilities,
};

function isDefaultEntry(row) {
  return Object.entries(row).every(([key, value]) => {
    if (key === "abilities") {
      return Array.isArray(value) && value.length === defaultAbilities.length
        && defaultAbilities.every(ability => value.includes(ability));
    }
    return Object.hasOwn(defaultEntry, key) && value === defaultEntry[key];
  });
}
export const gameModes = [
  ["auto", msg("Automatic")],
  ["brawl_ball", msg("Brawl Ball")],
  ["solo_showdown", msg("Solo Showdown")],
  ["duo_showdown", msg("Duo Showdown")],
  [trioShowdown, msg("Trio Showdown")],
];

export function gameModeLabel(mode) {
  const entry = gameModes.find(([key]) => key === mode);
  return entry ? t(entry[1]) : mode;
}

export const customActions = [
  ["objectives", msg("Collect objectives")],
  ["opponents", msg("Approach opponents")],
  ["allies", msg("Follow allies")],
  ["explore", msg("Explore")],
  ["hold", msg("Hold position")],
];
const abilityLabels = { super: msg("Super"), gadget: msg("Gadget"), hypercharge: msg("Hypercharge") };

export function readProfile(profile) {
  try {
    const doc = parse(profile);
    const tag = playerTag(doc.player_tag);
    if (doc.player_tag !== undefined && (typeof doc.player_tag !== "string" || (tag && !validTag(tag)))) {
      throw new Error(t("Enter a valid player tag for this profile."));
    }
    for (const [field, label] of [["trophy_region", t("Trophy counter region")], ["viewport", t("Game area")]]) {
      const bounds = doc[field];
      if (bounds === undefined) continue;
      if (!Array.isArray(bounds) || bounds.length !== 4
        || !bounds.every(value => Number.isFinite(value) && value >= 0 && value <= 1)
        || bounds[0] >= bounds[2] || bounds[1] >= bounds[3]) {
        throw new Error(t("{field} needs [left, top, right, bottom] coordinates from 0 to 1 with positive width and height.", { field: label }));
      }
    }

    if (
      doc.queue !== undefined &&
      (!Array.isArray(doc.queue) ||
        doc.queue.some(
          (row) => !row || typeof row !== "object" || Array.isArray(row),
        ))
    ) {
      throw new Error(t("Each brawler needs its own [[queue]] table."));
    }

    const queue = doc.queue ?? [{}];
    const library = doc.pyla_styles ?? {};
    if (typeof library !== "object" || Array.isArray(library) || Object.keys(library).length > 32 ||
      Object.entries(library).some(([name, code]) => !name.trim() || Array.from(name).length > 80 ||
        ["__proto__", "prototype", "constructor"].includes(name) || typeof code !== "string" ||
        !code.trim() || new TextEncoder().encode(code).length > 65536)) {
      throw new Error(t("Invalid Pyla playstyle library."));
    }
    for (const { style } of queue) {
      if (style === undefined || ["balanced", "support", "survive", "custom"].includes(style)) continue;
      if (typeof style !== "string" || !style.startsWith("pyla:") || !Object.hasOwn(library, style.slice(5))) {
        throw new Error(t("The queue references an unknown playstyle."));
      }
    }
    if (doc.default_playstyle !== undefined || doc.brawler_playstyles !== undefined) {
      const rules = doc.brawler_playstyles ?? {};
      const allowed = new Set(styleOptions(library).map(([key]) => key));
      if (!allowed.has(doc.default_playstyle ?? "balanced") || typeof rules !== "object" || Array.isArray(rules)
          || Object.entries(rules).some(([name, value]) => !name || rosterKey(name) !== name || !allowed.has(value))) {
        throw new Error(t("Invalid default or brawler playstyle."));
      }
    }
    const migrated = queue.some((row) => Object.hasOwn(row, trioShowdown));
    if (migrated) {
      const flags = queue.map((row) => row[trioShowdown] ?? false);
      if (flags.some((flag) => typeof flag !== "boolean")) {
        throw new Error(t("Trio Showdown scoring must be a boolean."));
      }
      if (doc.game_mode === undefined && flags.every(Boolean)) {
        doc.game_mode = trioShowdown;
      }
      for (const row of queue) delete row[trioShowdown];
    }
    if (doc.game_mode !== undefined && !gameModes.some(([value]) => value === doc.game_mode)) {
      throw new Error(t("Unknown game mode."));
    }
    if (doc.custom_priorities !== undefined && (
      !Array.isArray(doc.custom_priorities) || doc.custom_priorities.length !== customActions.length ||
      !customActions.every(([value]) => doc.custom_priorities.includes(value))
    )) {
      throw new Error(t("Custom playstyle priorities must contain each action once."));
    }
    if (
      queue.some(
        (row) => row.brawler !== undefined && typeof row.brawler !== "string",
      )
    ) {
      throw new Error(t("Brawler names must be text."));
    }
    if (
      queue.some(
        (row) =>
          row.manual_selection !== undefined &&
          typeof row.manual_selection !== "boolean",
      )
    ) {
      throw new Error(t("Manual selection must be true or false."));
    }
    for (const [index, entry] of queue.entries()) {
      for (const field of ["matches", "wins", "trophies"]) {
        const value = entry[field];
        if (value !== undefined && (!Number.isInteger(value) || value < 0))
          throw new Error(
            t("Queue entry {position}: {field} must be a nonnegative whole number.", { position: index + 1, field }),
          );
      }
    }

    const unlimited = queue.findIndex(
      (entry, index) => index < queue.length - 1 && !hasQueueTarget(entry),
    );
    const missingName = queue.findIndex(
      (entry) => entry.manual_selection && !entry.brawler?.trim(),
    );

    const issue = !queue.length
      ? t("Add a brawler before starting.")
      : missingName !== -1
        ? t("Name the brawler for manual selection in queue entry {position}.", { position: missingName + 1 })
        : unlimited === -1
          ? null
          : t("Set a match, win or trophy target for queue entry {position}.", { position: unlimited + 1 });

    const issueIndex =
      missingName >= 0 ? missingName : unlimited >= 0 ? unlimited : null;
    if (!doc.default_playstyle && !Object.keys(doc.brawler_playstyles ?? {}).length && queue.some(row => row.style && row.style !== "balanced")) {
      const { base, overrides } = styleRules(doc);
      if (queue.every(row => (row.style ?? "balanced") === (assignedStyle(overrides, row.brawler) ?? base))) {
        return { doc: withStyleRules(doc, base, overrides), issue, issueIndex, migrated: true };
      }
    }
    return { doc, issue, issueIndex, migrated };
  } catch (e) {
    return { error: e.message };
  }
}

export function Profile({
  profile,
  parsed,
  setProfile,
  name,
  open,
  save,
  saved,
  exportProfile,
  busy,
  active,
  editing,
  setEditing,
  editorFocus,
  selectEntry,
  finishEditing,
  move,
  remove,
  raw,
  setRaw,
  stats,
}) {
  const source = React.useRef(null);
  const profileFeedback = React.useId();
  React.useEffect(() => {
    if (raw) source.current?.focus();
  }, [raw]);

  const { doc, error, issue } = parsed;

  const rows = doc?.queue ?? [{}];
  const placeholder = rows.length === 1 && isDefaultEntry(rows[0]);
  const catalogQueue = placeholder ? [] : rows;
  const lastEntry = catalogQueue.at(-1);
  const canAddUnlimited = !lastEntry || hasQueueTarget(lastEntry);
  const entry = rows[editing];
  function edit(next) {
    setProfile(stringify({ ...doc, queue: next }));
  }

  function add(entry) {
    const next = [...catalogQueue];
    const existing = entry.brawler
      ? next.findIndex(
          (row) => rosterKey(row.brawler ?? "") === rosterKey(entry.brawler),
        )
      : -1;
    if (existing >= 0) {
      next[existing] = { ...next[existing], ...entry };
      selectEntry(existing);
    } else {
      const last = next.at(-1);
      const index = hasQueueTarget(entry) && last && !hasQueueTarget(last)
        ? next.length - 1 : next.length;
      next.splice(index, 0, entry);
      selectEntry(index);
    }
    edit(next);
  }

  return (
    <section className="page brawlers-page">
      <header className="tools spread profile-heading">
        <h1>{t("Brawlers")}</h1>
        <div className="tools">
          <span className="muted brawler-profile-name">{name}</span>
          {saved && <span className="hint" role="status">{t("Saved")}</span>}
          <Button variant="outline" onClick={open} disabled={busy || active}>
            <FolderOpen /> {t("Open")}
          </Button>
          <Button variant="outline" onClick={exportProfile} disabled={busy || !!issue || !!error}>
            {t("Export profile…")}
          </Button>
          <Button onClick={save} disabled={busy}>
            <Save /> {t("Save")}
          </Button>
        </div>
      </header>

      <div className="switcher" role="group" aria-label={t("Profile view")}>
        {[t("Brawler queue"), t("TOML source")].map((label, index) => (
          <Button
            key={label}
            variant={raw === !!index ? "secondary" : "ghost-muted"}
            aria-pressed={raw === !!index}
            onClick={() => setRaw(!!index)}
          >
            {label}
          </Button>
        ))}
        {!raw && !error && (
          <Button
            variant="ghost-muted"
            disabled={active || busy || !canAddUnlimited}
            title={t("Add a blank entry for the current in-game brawler")}
            onClick={() => add({ matches: 0 })}
          >
            <Plus /> {t("Add brawler")}
          </Button>
        )}
      </div>

      {raw ? (
        <>
          {(error || issue) && (
            <p id={profileFeedback} className="field-error" role="status">
              {error || issue}
            </p>
          )}
          <textarea
            ref={source}
            className="code"
            spellCheck={false}
            aria-label={t("TOML source")}
            aria-invalid={Boolean(error || issue) || undefined}
            aria-describedby={error || issue ? profileFeedback : undefined}
            value={profile}
            readOnly={active}
            onChange={(e) => setProfile(e.target.value)}
          />
        </>
      ) : error ? (
        <p role="alert">{t("Fix the profile in TOML source. {error}", { error })}</p>
      ) : (
        <div className="catalog-workspace">
          {(issue || !canAddUnlimited) && (
            <p className="hint">{issue || t("Only the last entry can run without a target.")}</p>
          )}
          <BrawlerPicker
            add={add}
            rows={catalogQueue}
            editing={active ? null : entry}
            readOnly={active}
            setEditing={setEditing}
            stats={stats}
          >
            {entry && !active && (
              <QueueEditor
                key={editorFocus}
                {...{ editing, entry, rows, doc, setProfile, edit, move, remove, finishEditing }}
                disabled={active || busy}
              />
            )}
          </BrawlerPicker>
        </div>
      )}
    </section>
  );
}

function BrawlerNameField({ name, onChange }) {
  const [draft, setDraft] = React.useState(null);
  return (
    <input
      placeholder={t("Current brawler")}
      aria-label={t("Brawler")}
      value={draft ?? brawlerName(name) ?? ""}
      onBlur={() => setDraft(null)}
      onChange={event => {
        const value = event.target.value;
        setDraft(value);
        onChange(canonicalBrawler(value));
      }}
    />
  );
}

function QueueEditor({ editing, entry, rows, doc, setProfile, edit, move, remove, finishEditing, disabled }) {
  const [editor, edges] = useScrollEdges(editing);
  React.useLayoutEffect(() => {
    editor.current.scrollIntoView({ block: "nearest" });
    editor.current.focus({ preventScroll: true });
  }, [editor]);

  const moveLimit = queueMoveLimit(rows);
  const preset = brawlersByKey.get(rosterKey(entry.brawler ?? ""))?.combat;
  const selected = { ...defaultEntry, ...preset, ...entry };
  const rules = styleRules(doc);
  const enabledAbilities = Array.isArray(selected?.abilities)
    ? selected.abilities
    : defaultAbilities;

  function field(key, value) {
    edit(
      rows.map((row, index) =>
        index === editing ? { ...row, [key]: value } : row,
      ),
    );
  }

  function shiftEntry(offset) {
    const target = editing + offset;
    if (target + offset < 0 || target + offset >= moveLimit) {
      editor.current?.focus({ preventScroll: true });
    }
    move(editing, target);
  }

  return (
    <div
      className="queue-editor overflow-fade"
      ref={editor}
      data-overflow-start={edges.start}
      data-overflow-end={edges.end}
      role="region"
      aria-label={t("Queue entry editor")}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented || event.nativeEvent.isComposing ||
            !event.currentTarget.contains(event.target) || event.target.closest('[aria-expanded="true"][role="combobox"]')) return;
        event.preventDefault();
        finishEditing();
      }}
      tabIndex={-1}
    >
      <div className="tools spread">
        <h2>{t("Edit entry {position}", { position: editing + 1 })}</h2>
        <Button
          size="icon-sm"
          variant="ghost-muted"
          title={t("Close editor (Esc)")}
          aria-label={t("Close editor")}
          aria-keyshortcuts="Escape"
          onClick={finishEditing}
        >
          <X aria-hidden="true" />
        </Button>
      </div>
      <div className="tools editor-name">
        <BrawlerNameField key={editing} name={selected.brawler} onChange={name => field("brawler", name)} />

        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("Move up")}
          disabled={editing === 0 || editing >= moveLimit}
          onClick={() => shiftEntry(-1)}
        >
          <ArrowUp />
        </Button>

        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("Move down")}
          disabled={editing + 1 >= moveLimit}
          onClick={() => shiftEntry(1)}
        >
          <ArrowDown />
        </Button>

        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("Remove")}
          onClick={() => remove(editing)}
        >
          <Trash2 />
        </Button>
      </div>

      <div className="fields editor-targets">
        {[
          ["matches", t("Matches")],
          ["wins", t("Wins")],
          ["trophies", t("Target trophies")],
        ].map(([key, label]) => (
          <NumberSetting
            key={key}
            label={label}
            value={selected[key] ?? 0}
            onChange={(value) => field(key, value)}
          />
        ))}

      </div>
      <div className="fields editor-options">
        {selected.brawler?.trim() && <label>
          {t("Brawler playstyle")}
          <Dropdown
            label={t("Brawler playstyle")}
            value={assignedStyle(rules.overrides, selected.brawler) ?? ""}
            disabled={disabled}
            onChange={value => setProfile(stringify(assignStyle(doc, selected.brawler, value)))}
            options={[["", t("Default ({playstyle})", { playstyle: styleName(rules.base) })], ...styleOptions(doc.pyla_styles)]}
          />
        </label>}
        <label>
          {t("Brawler selection")}
          <Dropdown
            label={t("Brawler selection")}
            value={selected.manual_selection ? "manual" : "automatic"}
            disabled={!selected.brawler?.trim()}
            onChange={(value) =>
              field("manual_selection", value === "manual")
            }
            options={[
              ["automatic", t("Automatic")],
              ["manual", t("Confirm in lobby")],
            ]}
          />
        </label>
      </div>

      <Disclosure title={t("Combat settings")}>
        <Button
          variant="ghost-muted"
          size="sm"
          disabled={!preset}
          onClick={() =>
            edit(
              rows.map((row, n) =>
                n === editing
                  ? { ...row, ...preset, abilities: defaultAbilities }
                  : row,
              ),
            )
          }
        >
          {t("Use brawler defaults")}
        </Button>
        <NumberSetting
          className="hold-field"
          label={t("Attack hold time (s)")}
          max={8}
          step="any"
          value={selected.hold_seconds ?? 0}
          onChange={(value) => field("hold_seconds", value)}
        />
        {selected.hold_seconds > 0 && (
          <p className="hint">
            {t("Charged attacks need multitouch input. Losing the target or pausing cancels the charge.")}
          </p>
        )}

        <div className="fields">
          {[
            ["reach", t("Attack range"), 0.05, 2],
            ["retreat_range", t("Retreat range"), 0, 2],
            ["super_reach", t("Super range"), 0.05, 2],
            ["projectile_speed", t("Projectile speed"), 0],
          ].map(([key, label, min, max]) => (
            <NumberSetting
              key={key}
              label={label}
              min={min}
              max={max}
              step="any"
              value={selected[key]}
              onChange={(value) => field(key, value)}
            />
          ))}
        </div>

        <p className="hint">
          {t("Range uses screen heights. Speed uses screen heights per second. Zero speed disables aim prediction.")}
        </p>

        <div className="toggles">
          <label>
            <Checkbox
              aria-label={t("Attack ignores walls")}
              checked={selected.lob === true}
              onCheckedChange={(checked) => field("lob", checked)}
            />
            {t("Attack ignores walls")}
          </label>

          <label>
            <Checkbox
              aria-label={t("Super ignores walls")}
              checked={selected.super_lob === true}
              onCheckedChange={(checked) => field("super_lob", checked)}
            />
            {t("Super ignores walls")}
          </label>

          {defaultAbilities.map((ability) => (
            <label key={ability}>
              <Checkbox
                aria-label={t(abilityLabels[ability])}
                checked={enabledAbilities.includes(ability)}
                onCheckedChange={(checked) =>
                  field(
                    "abilities",
                    checked
                      ? [...enabledAbilities, ability]
                      : enabledAbilities.filter((item) => item !== ability),
                  )
                }
              />
              {t(abilityLabels[ability])}
            </label>
          ))}
        </div>
      </Disclosure>
    </div>
  );
}
