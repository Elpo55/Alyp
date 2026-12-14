import { useEffect, useState } from "react";
import { ArrowRight } from "lucide-react";
import { Button } from "../ui/Button";
import { errorMessage } from "./error-message";
import { msg, t } from "./i18n";

const greetings = [
  [5, msg("Hey, {name}")],
  [12, msg("Good morning, {name}")],
  [18, msg("Good afternoon, {name}")],
  [24, msg("Good evening, {name}")],
];

function greetingAt(time) {
  return greetings.find(([end]) => time.getHours() < end);
}

export function DashboardGreeting({ name }) {
  const [greeting, setGreeting] = useState(() => greetingAt(new Date())[1]);
  useEffect(() => {
    let timer;
    const update = () => {
      clearTimeout(timer);
      const now = new Date();
      const [end, text] = greetingAt(now);
      setGreeting(text);
      const next = new Date(now);
      next.setHours(end, 0, 0, 0);
      timer = setTimeout(update, Math.max(1, next - now));
    };
    update();
    window.addEventListener("focus", update);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("focus", update);
    };
  }, []);
  return <h1>{name ? t(greeting, { name }) : t("Hey")}</h1>;
}

export function DisplayNameForm({ name, onSave, welcome = false }) {
  const [draft, setDraft] = useState(name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const changed = draft.trim() && draft.trim() !== name;
  async function submit(event) {
    event.preventDefault();
    if (!changed || busy) return;
    setBusy(true);
    setError("");
    try {
      await onSave(draft.trim());
    } catch (error) {
      setError(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }
  return (
    <form className="display-name-form" onSubmit={submit}>
      <label htmlFor="display-name">
        {welcome ? t("Your name") : t("Display name")}
      </label>
      <input
        id="display-name"
        autoComplete="given-name"
        autoFocus={welcome}
        maxLength={48}
        placeholder={t("e.g. Alex")}
        required
        readOnly={busy}
        aria-describedby={error ? "display-name-error" : undefined}
        value={draft}
        onChange={(event) => {
          setDraft(event.target.value);
          setError("");
        }}
      />
      {error && <p id="display-name-error" role="alert">{error}</p>}
      <Button type="submit" disabled={!changed || busy}>
        {welcome ? t("Continue") : t("Save name")}
        {welcome && <ArrowRight aria-hidden="true" />}
      </Button>
    </form>
  );
}

export function Welcome({ onSave }) {
  return (
    <div className="welcome">
      <header className="welcome-brand">
        <img src="brand.png" width="26" height="26" alt="" />
        Alyp
      </header>
      <div className="welcome-layout">
        <main className="welcome-panel">
          <h1>{t("Welcome to Alyp")}</h1>
          <DisplayNameForm name="" onSave={onSave} welcome />
        </main>
      </div>
    </div>
  );
}
