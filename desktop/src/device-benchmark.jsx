import { useEffect, useRef, useState } from "react";
import { Gauge } from "lucide-react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { PanelState } from "./panel-state";

function Report({ result }) {
  const {
    serial, capture, capture_fps: fps, width, height, first_frame_ms: first, visible, adb_ms: adb,
    provider, load_ms: load, median_ms: median, p95_ms: p95, samples, target_fps: target,
  } = result;
  const rows = [
    ["Capture", capture === "video" ? "H.264" : "PNG"],
    ["Viewport", width + " × " + height],
    ["ADB round trip", adb == null ? "Unavailable" : adb + " ms"],
    ["Game window", visible ? "In focus" : "In background"],
    ["First frame", first + " ms"],
    ["Capture rate", fps == null ? "Unavailable" : fps + " FPS"],
    ["Inference", provider.replace("ExecutionProvider", "")],
    ["Model warmup", load + " ms"],
    ["Median inference", median + " ms"],
    ["95th percentile", p95 + " ms"],
  ];
  const limit = 1000 / target;
  let note;
  if (fps == null) note = "Only one frame arrived. Try again with movement on screen.";
  else if (median > limit) note = "Vision takes longer than the " + target + " FPS budget. Try another inference provider.";
  else if (fps < target) note = "Capture is below " + target + " FPS. A still screen can lower the measured rate.";
  else if (p95 > limit) note = "Some frames take longer than the " + target + " FPS budget.";
  else note = "Capture and vision both reached the " + target + " FPS target in this test.";
  return (
    <div className="benchmark-result">
      <strong>{serial}</strong>
      <dl className="debug-timings">
        {rows.map(([name, value]) => <div key={name}><dt>{name}</dt><dd>{value}</dd></div>)}
      </dl>
      <p>{note}</p>
      <p className="hint">Vision ran {samples} times on the last frame. The ADB check sends no touch input.</p>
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
      <Button ref={button} variant="outline" onClick={run}><Gauge aria-hidden="true" />Run benchmark</Button>
      {dialog && (
        <Dialog title="Device benchmark" finalFocus={button} onClose={close} className="device-benchmark">
          {dialog.loading ? (
            <PanelState loading action={<Button variant="outline" onClick={close}>Cancel</Button>}>
              Measuring capture and vision on {serial}…
            </PanelState>
          ) : dialog.error ? (
            <PanelState error action={<Button variant="outline" onClick={run}>Retry</Button>}>{dialog.error}</PanelState>
          ) : (
            <Report result={dialog.result} />
          )}
        </Dialog>
      )}
    </>
  );
}
