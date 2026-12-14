import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { ChevronDown, Download, Monitor, Pause, Play } from "lucide-react";
import { Button } from "../ui/Button";
import { DeviceBenchmark } from "./device-benchmark";
import { t } from "./i18n";
import { sessionText } from "./i18n/session";

export function Debug({ serial, profile, openDashboard, preview, frozen, setFrozen, status: session, statusError, task, api, showTimings, setShowTimings }) {
  const { image, status } = useSyncExternalStore(preview.subscribe, preview.getSnapshot);
  const current = status ?? session;
  const imageSource = useMemo(() => image && "data:image/jpeg;base64," + image, [image]);
  const live = !frozen && !statusError && (current.frame_live ?? Boolean(current.active && !current.paused));
  const name = frozen ? t("Frozen frame") : live ? t("Latest game frame") : t("Last captured frame");
  const timings = (live || frozen) && current.timings;
  const [rates, setRates] = useState(null);
  const counters = useRef(null);
  const displayed = useRef(0);
  counters.current = timings || null;
  useEffect(() => {
    if (!live) {
      setRates(null);
      return;
    }
    const sample = () => ({
      time: performance.now(),
      engineTime: counters.current?.sample_time,
      captureStarted: counters.current?.capture_started,
      shown: displayed.current,
      source: counters.current?.captured != null ? "total" : counters.current?.capture,
      captured:
        counters.current?.captured ?? (counters.current?.capture === "video"
          ? counters.current?.decoded
          : counters.current?.used),
      processed: counters.current?.used,
    });
    let previous = sample();
    const timer = setInterval(() => {
      const next = sample();
      const rate = (key, elapsed) => {
        const delta = next[key] - previous[key];
        if (!Number.isFinite(delta) || delta < 0) return null;
        if (delta === 0) return 0;
        return elapsed > 0 ? Math.round(delta / elapsed) : null;
      };
      const elapsed = (next.time - previous.time) / 1000;
      const measured = next.engineTime != null && previous.engineTime != null
        ? next.engineTime - previous.engineTime : elapsed;
      const continuous = next.captureStarted === previous.captureStarted;
      setRates({
        preview: rate("shown", elapsed),
        capture: continuous && next.source === previous.source ? rate("captured", measured) : null,
        processing: continuous ? rate("processed", measured) : null,
      });
      previous = next;
    }, 1000);
    return () => clearInterval(timer);
  }, [live, current.queue_revision]);
  const state = sessionText(current.state);
  const delivery = sessionText(current.delivery);
  const interruption = statusError ? t("Waiting for the session engine…")
    : current.paused ? t("Session paused")
    : current.frame_stale ? t("Waiting for a fresh Android frame")
    : !current.selection && state;
  const details = timings && showTimings ? [
    [t("Delivery"), delivery],
    [t("Capture"), { video: "H.264", snapshot: "PNG" }[timings.capture]],
    [t("Resolution"), timings.capture_size?.join(" × ")],
    [t("Inference"), timings.provider?.replace("ExecutionProvider", "")],
    [t("Before processing"), timings.arrival_age_ms, "ms"],
    [t("Vision"), timings.vision_ms, "ms"],
    [t("Decision"), timings.decision_ms, "ms"],
    [t("Last menu read"), timings.ocr_ms, "ms"],
    current.frame_age_ms != null ? [t("Frame age"), current.frame_age_ms, "ms"] : [t("Processing latency"), current.ms, "ms"],
  ].filter(([, value]) => value != null && value !== "") : [];
  return (
    <section className="page debug-page">
      <header className="tools spread">
        <h1>{t("Debug")}</h1>
        <div className="tools">
          {serial && !session.active && !statusError && (
            <DeviceBenchmark key={serial} api={api} serial={serial} profile={profile} />
          )}
          {image && (live || frozen) && <Button variant="outline" onClick={() => setFrozen(!frozen)}>
            {frozen ? <Play aria-hidden="true" /> : <Pause aria-hidden="true" />}
            {frozen ? t("Resume preview") : t("Freeze preview")}
          </Button>}
          {image && <Button variant="outline" onClick={() => task(() => api("export", { jpeg: image }))}>
            <Download aria-hidden="true" />{t("Export JPEG")}
          </Button>}
        </div>
      </header>
      <figure className="debug-capture">
        <figcaption>
          <strong>{image ? name : t("Game preview")}</strong>
          {image && (statusError || current.active) && <span role="status">{live || frozen ? state : interruption}</span>}
        </figcaption>
        <div className="debug-stage">
          {image ? (
            <img
              alt={name}
              decoding="async"
              src={imageSource}
              onLoad={() => displayed.current++}
            />
          ) : (
            <div className="debug-placeholder">
              <Monitor size={24} aria-hidden="true" />
              <p>
                {statusError || current.active ? interruption || t("Waiting for a game frame…") : t("No active session.")}
              </p>
              {!current.active && !statusError && (
                <Button variant="outline" onClick={openDashboard}>{t("Open dashboard")}</Button>
              )}
            </div>
          )}
        </div>
        {(live || frozen) && (
          <footer className="debug-metrics">
            {live && rates && (
              <div className="debug-rates">
                {rates.capture != null && <span>{t("{fps} FPS capture", { fps: rates.capture })}</span>}
                {rates.processing != null && <span>{t("{fps} FPS decisions", { fps: rates.processing })}</span>}
                <span>{t("{fps} FPS preview", { fps: rates.preview })}</span>
              </div>
            )}
            {timings && <Button variant="ghost-muted" size="sm" aria-expanded={showTimings}
              aria-controls={showTimings ? "debug-timings" : undefined} onClick={() => setShowTimings(value => !value)}>
              {t("Frame details")} <ChevronDown aria-hidden="true" />
            </Button>}
            {timings && showTimings && (
              <dl id="debug-timings" className="debug-timings">
                {details.map(([label, value, unit]) => <div key={label}>
                  <dt>{label}</dt><dd>{unit ? t("{value} ms", { value }) : value}</dd>
                </div>)}
              </dl>
            )}
            {!timings && delivery && <span>{delivery}</span>}
          </footer>
        )}
      </figure>
    </section>
  );
}
