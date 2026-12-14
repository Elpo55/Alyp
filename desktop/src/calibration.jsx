import { useState } from "react";
import { ArrowLeft, FolderOpen, Save, Undo2 } from "lucide-react";
import { Button } from "../ui/Button";
import { Disclosure } from "./disclosure";
import { NumberSetting } from "./number-setting";
import { msg, t } from "./i18n";

const stepLabels = [
  msg("Top-left corner of the game"),
  msg("Bottom-right corner of the game"),
  msg("Movement joystick center"),
  msg("Attack button"),
  msg("Super button"),
  msg("Gadget button"),
  msg("Hypercharge button"),
];

export function Calibration({ capture, points, setPoints, open, save, back, busy }) {
  const steps = stepLabels.map(label => t(label));
  const [position, setPosition] = useState(["50", "50"]);
  const [start, end] = points;
  const outside = points.findIndex(
    ([x, y], i) =>
      i >= 2 && (x < start[0] || x > end[0] || y < start[1] || y > end[1]),
  );
  const issue =
    end && (end[0] <= start[0] || end[1] <= start[1])
      ? t("Place the bottom-right corner below and to the right of the top-left corner.")
      : outside >= 0
        ? t("Move point {number} ({step}) inside the game area.", { number: outside + 1, step: steps[outside] })
        : "";
  function coordinate(index, axis, value) {
    setPoints(
      points.map((point, i) =>
        i === index ? point.map((v, a) => (a === axis ? value / 100 : v)) : point,
      ),
    );
  }
  return (
    <section className="page">
      <div className="tools spread">
        <h1>{t("Calibration")}</h1>
        <Button variant="ghost" onClick={back} disabled={busy}>
          <ArrowLeft />
          {t("Device settings")}
        </Button>
      </div>

      <div className="tools">
        <Button variant="outline" onClick={open} disabled={busy}>
          <FolderOpen />
          {t("Open screenshot")}
        </Button>

        <Button
          variant="ghost"
          disabled={busy || !points.length}
          onClick={() => setPoints(points.slice(0, -1))}
        >
          <Undo2 />
          {t("Undo last point")}
        </Button>
      </div>

      {capture ? (
        <>
          <p aria-live="polite">
            {issue ||
              (points.length < 7
                ? steps[points.length] + " (" + (points.length + 1) + "/7)"
                : t("Check the seven points before saving."))}
          </p>

          {points.length < 7 && (
            <form
              className="tools coordinate-entry"
              onSubmit={(event) => {
                event.preventDefault();
                if (busy) return;
                setPoints([...points, position.map((value) => Number(value) / 100)]);
                setPosition(["50", "50"]);
              }}
            >
              {["X", "Y"].map((axis, index) => (
                <label key={axis}>
                  {axis} (%)
                  <input
                    aria-label={t("Next point {axis} (%)", { axis })}
                    type="number"
                    min="0"
                    max="100"
                    step="0.1"
                    required
                    disabled={busy}
                    value={position[index]}
                    onChange={(event) =>
                      setPosition(
                        position.map((value, i) =>
                          i === index ? event.target.value : value,
                        ),
                      )
                    }
                  />
                </label>
              ))}
              <Button type="submit" variant="outline" disabled={busy || position.includes("")}>
                {t("Place point")}
              </Button>
            </form>
          )}

          <div
            className="cal-image"
            onClick={(event) => {
              if (busy || points.length >= 7) return;
              const bounds = event.currentTarget.getBoundingClientRect();
              const x = (event.clientX - bounds.left) / bounds.width;
              const y = (event.clientY - bounds.top) / bounds.height;
              setPoints([...points, [x, y]]);
            }}
          >
            <img src={capture.url} alt={capture.name} draggable={false} />

            {points.map(([x, y], i) => (
              <span key={i} style={{ left: x * 100 + "%", top: y * 100 + "%" }}>
                {i + 1}
              </span>
            ))}
          </div>

          {points.length > 0 && (
            <Disclosure title={t("Adjust marked points")}>
              <table className="coordinate-table">
                <thead>
                  <tr>
                    <th>{t("Point")}</th>
                    <th>X (%)</th>
                    <th>Y (%)</th>
                  </tr>
                </thead>
                <tbody>
                  {points.map((point, index) => (
                    <tr key={index}>
                      <th scope="row">
                        {index + 1}. {steps[index]}
                      </th>
                      {point.map((value, axis) => (
                        <td key={axis}>
                          <NumberSetting
                            label={<span className="sr-only">{steps[index]} {axis === 0 ? "X" : "Y"} (%)</span>}
                            max={100}
                            step="any"
                            disabled={busy}
                            value={Math.round(value * 100000) / 1000}
                            onChange={(next) => coordinate(index, axis, next)}
                          />
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </Disclosure>
          )}

          <div>
            <Button
              variant="outline"
              disabled={busy || points.length !== 7 || !!issue}
              onClick={save}
            >
              <Save />
              {t("Save")}
            </Button>
          </div>
        </>
      ) : (
        <p className="muted">
          {t("Open a landscape screenshot to mark your in-game controls.")}
        </p>
      )}
    </section>
  );
}
