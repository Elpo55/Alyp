import { useEffect, useRef, useState } from "react";
import { Gauge } from "lucide-react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { PanelState } from "./panel-state";
import { t } from "./i18n";

function Report({ result }) {
  const {
    serial, capture, capture_fps: fps, width, height, first_frame_ms: first, visible, adb_ms: adb,
    provider, load_ms: load, median_ms: median, p95_ms: p95, samples, target_fps: target,
  } = result;
  const ms = value => t("{value} ms", { value });
  const rows = [
    [t("Capture"), capture === "video" ? "H.264" : "PNG"],
    [t("Viewport"), width + " × " + height],
    [t("ADB round trip"), adb == null ? t("Unavailable") : ms(adb)],
    [t("Game window"), visible ? t("In focus") : t("In background")],
    [t("First frame"), ms(first)],
    [t("Capture rate"), fps == null ? t("Unavailable") : fps + " FPS"],
    [t("Inference"), provider.replace("ExecutionProvider", "")],
    [t("Model warmup"), ms(load)],
    [t("Median inference"), ms(median)],
    [t("95th percentile"), ms(p95)],
  ];
  const limit = 1000 / target;
  let note;
  if (fps == null) note = t("Only one frame arrived. Try again with movement on screen.");
  else if (median > limit) note = t("Vision takes longer than the {fps} FPS budget. Try another inference provider.", { fps: target });
  else if (fps < target) note = t("Capture is below {fps} FPS. A still screen can lower the measured rate.", { fps: target });
  else if (p95 > limit) note = t("Some frames take longer than the {fps} FPS budget.", { fps: target });
  else note = t("Capture and vision both reached the {fps} FPS target in this test.", { fps: target });
  return (
    <div className="benchmark-result">
      <strong>{serial}</strong>
      <dl className="debug-timings">
        {rows.map(([name, value]) => <div key={name}><dt>{name}</dt><dd>{value}</dd></div>)}
      </dl>
      <p>{note}</p>
      <p className="hint">{t("Vision ran {count} times on the last frame. The ADB check sends no touch input.", { count: samples })}</p>
    </div>
  );
}

export function DeviceBenchmark({ api, serial, profile }) {
  const [dialog, setDialog] = useState(null);
  const pending = useRef(null);
  const button = useRef(null);
  function stop() {
    const id = pending.current;
    pending.current = null;
    if (id) api("cancelBenchmark", { id }).catch(() => {});
  }
  useEffect(() => stop, [api]);
  function close() {
    stop();
    setDialog(null);
  }
  async function run() {
    if (pending.current) return;
    const id = crypto.getRandomValues(new Uint32Array(4)).join("-");
    pending.current = id;
    setDialog({ loading: true });
    try {
      const result = await api("deviceBenchmark", { id, serial, profile });
      if (pending.current === id) setDialog({ result });
    } catch (error) {
      if (pending.current === id) setDialog({ error: error.message || String(error) });
    } finally {
      if (pending.current === id) pending.current = null;
    }
  }
  return (
    <>
      <Button ref={button} variant="outline" onClick={run}><Gauge aria-hidden="true" />{t("Run benchmark")}</Button>
      {dialog && (
        <Dialog title={t("Device benchmark")} finalFocus={button} onClose={close} className="device-benchmark">
          {dialog.loading ? (
            <PanelState loading action={<Button variant="outline" onClick={close}>{t("Cancel")}</Button>}>
              {t("Measuring capture and vision on {device}…", { device: serial })}
            </PanelState>
          ) : dialog.error ? (
            <PanelState error action={<Button variant="outline" onClick={run}>{t("Retry")}</Button>}>{dialog.error}</PanelState>
          ) : (
            <Report result={dialog.result} />
          )}
        </Dialog>
      )}
    </>
  );
}
