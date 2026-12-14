import { useEffect, useState } from "react";
import { Bot, Send } from "lucide-react";
import { Button } from "../ui/Button";
import { Checkbox } from "../ui/Checkbox";
import { PanelState } from "./panel-state";
import { Dropdown } from "./dropdown";
import { errorMessage as message } from "./error-message";
import { msg, t, tx } from "./i18n";

const alertOptions = [
  ["goal_alerts", "AlertsEnabled", msg("Goal alerts by direct message")],
  [
    "failure_alerts",
    "FailureAlertsEnabled",
    msg("Session failure alerts by direct message"),
  ],
];

const liveStates = new Set(["Connecting", "Connected", "Reconnecting", "Stopping"]);
// Bot states arrive in English from the host; known ones are translated for display.
const stateLabels = new Map([
  ["Connecting", msg("Connecting")],
  ["Connected", msg("Connected")],
  ["Reconnecting", msg("Reconnecting")],
  ["Stopping", msg("Stopping")],
  ["Stopped", msg("Stopped")],
]);
const reportIntervals = () => [0, 5, 15, 30, 60].map((minutes) => [
  String(minutes), minutes === 0 ? t("Off") : t("Every {count} minutes", { count: minutes }),
]);

export function Integrations({ chooseDevice, request, serial, profile, minimized }) {
  const [states, setStates] = useState(null);
  const [statusError, setStatusError] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [settings, setSettings] = useState(null);
  const [settingsError, setSettingsError] = useState("");
  const [settingsAttempt, setSettingsAttempt] = useState(0);
  const monitor = !states || liveStates.has(states.discord) || liveStates.has(states.telegram);
  useEffect(() => {
    if (!monitor || minimized || busy) return;
    let disposed = false,
      timer;
    async function poll() {
      try {
        const result = await request("bots");
        if (!disposed) {
          setStates(result);
          setStatusError("");
        }
      } catch (error) {
        if (!disposed) setStatusError(message(error));
      } finally {
        if (!disposed) timer = setTimeout(poll, 1500);
      }
    }
    poll();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [request, monitor, minimized, busy]);
  useEffect(() => {
    let disposed = false;
    request("integrationSettings")
      .then((saved) => {
        if (!disposed) setSettings(saved);
      })
      .catch((error) => {
        if (!disposed) setSettingsError(message(error));
      });
    return () => {
      disposed = true;
    };
  }, [request, settingsAttempt]);
  function remember(platform, field, value) {
    request("saveIntegrationSetting", { platform, field, value }).catch(
      (error) => setError(message(error)),
    );
  }
  async function storeToken(form, platform, save) {
    const input = form.elements.token;
    setBusy(true);
    setError("");
    try {
      await request(save ? "saveBotToken" : "forgetBotToken", {
        platform,
        ...(save ? { token: input.value } : {}),
      });
      setSettings(previous => ({
        ...previous,
        [platform]: { ...previous[platform], hasToken: save },
      }));
      input.value = "";
    } catch (error) {
      setError(message(error));
    } finally {
      setBusy(false);
    }
  }
  async function toggle(event, platform, running) {
    event.preventDefault();
    const form = event.currentTarget;
    setBusy(true);
    setError("");
    try {
      if (running) {
        setStates(await request("botStop", { platform }));
      } else {
        const config = Object.fromEntries(new FormData(form));
        for (const [field] of alertOptions)
          config[field] = settings[platform]?.[field] === true;
        config.report_minutes = settings[platform]?.report_minutes ?? 0;
        setStates(await request("botStart", { platform, serial, profile, config }));
        form.elements.token.value = "";
      }
    } catch (error) {
      setError(message(error));
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <p className="hint">
        {serial ? t("Bots use the dashboard queue.") + " " : ""}{t("Keep Alyp open while connected.")}
      </p>
      {!serial && <Button variant="outline" onClick={chooseDevice}>{t("Select Android device")}</Button>}
      {(error || statusError) && (
        <p role="alert" className="error">
          {error || statusError}
        </p>
      )}
      {settingsError ? (
        <PanelState error action={
          <Button variant="outline" onClick={() => {
            setSettingsError("");
            setSettingsAttempt(attempt => attempt + 1);
          }}>{t("Retry")}</Button>
        }>
          {t("Could not load integration settings. {error}", { error: settingsError })}
        </PanelState>
      ) : !settings && <PanelState loading>{t("Loading integrations…")}</PanelState>}
      {settings && (
        <div className="panel-grid">
          {[
            ["discord", "Discord", Bot],
            ["telegram", "Telegram", Send],
          ].map(([id, name, Icon]) => {
            const state = states?.[id] || (states ? "Stopped" : t("Checking status…"));
            const running = liveStates.has(state);
            const device = states?.[id + "Device"];
            return (
              <form
                className="box settings-card"
                key={id}
                onSubmit={(event) => toggle(event, id, running)}
              >
                <h2>
                  <Icon size={18} /> {name}
                </h2>
                <p className="hint">
                  {id === "discord"
                    ? t("Invite the bot to your server with application commands enabled, then use /alyp.")
                    : t("Create the bot with BotFather. Send commands in a private chat with it.")}
                </p>
                {running && device && (
                  <p className="hint">
                    {serial && device !== serial
                      ? tx("Android device {device}. Reconnect this bot to use {serial}.", { device: <code>{device}</code>, serial })
                      : tx("Android device {device}", { device: <code>{device}</code> })}
                  </p>
                )}
                <div className="form-stack">
                  <label>
                    {t("Bot token")}
                    <input
                      name="token"
                      type="password"
                      autoComplete="off"
                      required={!settings[id]?.hasToken}
                      placeholder={settings[id]?.hasToken ? t("Use saved token") : undefined}
                      disabled={running || busy}
                    />
                  </label>
                  {!running && (settings.canSaveToken || settings[id]?.hasToken) && (
                    <div className="tools">
                      {settings.canSaveToken && (
                        <Button type="button" variant="outline" disabled={busy}
                          onClick={event => storeToken(event.currentTarget.form, id, true)}>
                          {t("Save token on this device")}
                        </Button>
                      )}
                      {settings[id]?.hasToken && (
                        <Button type="button" variant="ghost" disabled={busy}
                          onClick={event => storeToken(event.currentTarget.form, id, false)}>
                          {t("Forget saved token")}
                        </Button>
                      )}
                    </div>
                  )}
                  <label>
                    {t("Authorized user ID")}
                    <input
                      name="owner"
                      defaultValue={settings[id]?.owner ?? ""}
                      inputMode="numeric"
                      pattern="[1-9][0-9]*"
                      maxLength={20}
                      required
                      disabled={running || busy}
                      onChange={(event) =>
                        remember(id, "owner", event.target.value)
                      }
                    />
                  </label>
                  {id === "discord" && (
                    <label>
                      {t("Server ID")}
                      <input
                        name="guild"
                        defaultValue={settings[id]?.guild ?? ""}
                        inputMode="numeric"
                        pattern="[1-9][0-9]*"
                        maxLength={20}
                        required
                        disabled={running || busy}
                        onChange={(event) =>
                          remember(id, "guild", event.target.value)
                        }
                      />
                    </label>
                  )}
                  {alertOptions.map(([field, stateKey, label]) => (
                    <label key={field} className="checkbox-label">
                      <Checkbox
                        checked={
                          running
                            ? states[id + stateKey] === true
                            : settings[id]?.[field] === true
                        }
                        disabled={running || busy}
                        onCheckedChange={(checked) => {
                          setSettings((previous) => ({
                            ...previous,
                            [id]: { ...previous[id], [field]: checked },
                          }));
                          remember(id, field, checked === true);
                        }}
                      />
                      {t(label)}
                    </label>
                  ))}
                  <label>
                    {t("Private progress reports with preview")}
                    <Dropdown
                      label={t("{platform} progress reports", { platform: name })}
                      value={String(running ? states[id + "ReportMinutes"] ?? 0 : settings[id]?.report_minutes ?? 0)}
                      options={reportIntervals()}
                      disabled={running || busy}
                      onChange={(value) => {
                        const minutes = Number(value);
                        setSettings((previous) => ({
                          ...previous,
                          [id]: { ...previous[id], report_minutes: minutes },
                        }));
                        remember(id, "report_minutes", minutes);
                      }}
                    />
                  </label>
                </div>
                {states?.[id + "Alert"] && (
                  <p className="error" role="alert">
                    {states[id + "Alert"]}
                  </p>
                )}
                <div className="tools spread">
                  <span role="status">{stateLabels.has(state) ? t(stateLabels.get(state)) : state}</span>
                  <Button
                    type="submit"
                    disabled={
                      !states || busy || (!running && !serial) || state === "Stopping"
                    }
                  >
                    {running ? t("Disconnect") : t("Connect")}
                  </Button>
                </div>
              </form>
            );
          })}
        </div>
      )}
    </>
  );
}
