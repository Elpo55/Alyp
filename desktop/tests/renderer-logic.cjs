const { test } = require("node:test");
const assert = require("node:assert/strict");
const { performanceMode, performanceModes, performanceSettings } = require("../src/performance.js");
const { trophyChange } = require("../src/history-result.js");
const { createPreview, PreviewClock, sessionSnapshot } = require("../src/session-state.js");

test("idle debug polls preserve the last frame without rerendering it", () => {
  const preview = createPreview();
  let changes = 0;
  const unsubscribe = preview.subscribe(() => changes++);
  const last = { active: false, state: "Session ended", preview_cursor: "old:1" };
  preview.update({ ...last, active: true, image: "image", queue: [{ brawler: "Ruby" }] });
  assert.equal(preview.getSnapshot().status.queue, undefined);
  preview.update(last);
  const still = preview.getSnapshot();
  preview.update({ ...last, frame_age_ms: 5000 });
  assert.equal(preview.getSnapshot(), still);
  assert.equal(still.image, "image");
  assert.equal(changes, 2);
  preview.update({ ...last, state: "Connection lost" });
  assert.equal(changes, 3);
  preview.update({ ...last, preview_cursor: null });
  assert.equal(preview.getSnapshot().image, null);
  unsubscribe();
  preview.clear();
  assert.equal(changes, 4);
});

function frame(used, fps = 20, capture = 1) {
  return {
    preview_cursor: String(used),
    timings: { used, sample_time: used / fps, capture_started: capture },
  };
}

test("the preview keeps a steady cadence without catching up in bursts", () => {
  const clock = new PreviewClock();
  assert.equal(clock.next(frame(0), null, 0, 3), 80);
  for (let i = 1; i <= 20; i++) {
    const started = clock.due + i % 8;
    const due = clock.next(frame(i), String(i - 1), started, started + 8);
    assert.ok(Math.abs(due - (80 + i * 50)) < 0.001);
    assert.equal(clock.alignToDisplay, false);
  }
  assert.equal(clock.next(frame(21), "20", 1150, 1160), 1200);
  assert.equal(clock.alignToDisplay, true);
  assert.equal(clock.next(frame(22), "21", 1200, 1290), 1306);
  assert.equal(clock.next(frame(0, 4, 2), "22", 1306, 1312), 1386);
  assert.equal(clock.alignToDisplay, false);
  assert.equal(clock.next(frame(1, 4, 2), "0", 1386, 1392), 1636);
});

test("the preview caps fast feeds at 20 FPS and backs off on an unchanged image", () => {
  const clock = new PreviewClock();
  clock.next(frame(1, 60), null, 0, 0);
  assert.equal(clock.next(frame(2, 60), "1", 130, 131), 180);
  assert.equal(clock.alignToDisplay, true);
  assert.equal(clock.next(frame(2, 60), "2", 180, 181), 280);
  assert.equal(clock.alignToDisplay, false);
  assert.equal(clock.next(frame(2, 60), "2", 280, 281), 480);
  assert.equal(clock.next(frame(2, 60), "2", 480, 481), 730);
  assert.equal(clock.next(frame(3, 60), "2", 730, 731), 780);
});

test("live actions only refresh the dashboard and recording sizes only refresh logs", () => {
  const status = {
    active: true, phase: "playing", state: "Exploring", queue_revision: "one",
    queue: [{ brawler: "Bull" }], recording: { bytes: 42 },
  };
  const poll = { ...status, queue: undefined };
  const move = { ...poll, state: "Moving" };
  const recording = { ...poll, recording: { bytes: 123 } };
  for (const page of ["session", "debug", "logs", "history", "profile", "settings"]) {
    const snapshot = sessionSnapshot(status, page);
    assert.equal(snapshot, sessionSnapshot(poll, page));
    assert.equal(snapshot !== sessionSnapshot(move, page), page === "session");
    assert.equal(snapshot !== sessionSnapshot(recording, page), page === "logs");
    for (const change of [{ paused: true }, { failed: true }, { queue_revision: "two" },
      { matches: 1 }, { selection: { id: 2 } }, { phase: "waiting-game" }]) {
      assert.notEqual(snapshot, sessionSnapshot({ ...poll, ...change }, page));
    }
  }
});

test("performance presets only modify capture and processing limits", () => {
  const game = {
    provider: "cuda", gpu_fp16: true, player_tag: "#Q2", confidence: 0.8,
    queue: [{ brawler: "Bull", trophies: 1000 }],
  };
  const profile = { ...game, threads: 7, menu_fps: 3, capture_bitrate: 5500000 };
  assert.equal(performanceMode(game), "Balanced");
  assert.equal(performanceMode(profile), "Custom");
  const original = performanceSettings(profile);
  for (const [mode, preset] of Object.entries(performanceModes)) {
    const updated = { ...profile, ...preset };
    assert.equal(performanceMode(updated), mode);
    assert.deepEqual(updated, { ...preset, ...game });
    assert.deepEqual({ ...updated, ...original }, { ...game, ...original });
  }
  assert.equal(performanceModes["Power saver"].low_memory_cpu, true);
  assert.ok(performanceModes["Power saver"].combat_fps < performanceModes.Balanced.combat_fps);
  assert.ok(performanceModes["High FPS"].combat_fps > performanceModes.Balanced.combat_fps);
});

test("confirmed trophies win over estimates and absent data never looks like a draw", () => {
  assert.deepEqual(trophyChange({ before: 991, after: 1002 }, { trophy_delta: -1 }), {
    label: "+11", description: "991 to 1,002 trophies", direction: 1,
  });
  assert.equal(trophyChange({ before: 40, after: 40 }).label, "0");
  assert.equal(trophyChange({ before: 2, after: 0 }).label, "-2");
  assert.equal(trophyChange({ before: 42, after: null }, { trophy_delta: 4 }).label, "≈+4");
  assert.equal(trophyChange(undefined, { trophy_delta: -5 }).direction, -1);
  assert.equal(trophyChange({ after: 22 }), null);
  assert.equal(trophyChange(null, { trophy_delta: "7" }), null);
  assert.equal(trophyChange(), null);
});
