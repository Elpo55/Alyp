// Translated where displayed; msg() marks the text for the translation checker.
const msg = (text) => text;
export const sessionLabels = new Map([
  ["starting", msg("Starting")],
  ["menu", msg("In menus")],
  ["selection", msg("Selection confirmed")],
  ["waiting-game", msg("Waiting for game")],
  ["waiting-lobby", msg("Waiting for lobby")],
  ["waiting-input", msg("Input suspended")],
  ["waiting-player", msg("Locating player")],
  ["match-intro", msg("Waiting for match to start")],
  ["returning-lobby", msg("Returning to lobby")],
  ["respawning", msg("Waiting to respawn")],
  ["reconnecting", msg("Reconnecting")],
  ["recovering-capture", msg("Restarting capture")],
  ["playing", msg("Playing")],
  ["paused", msg("Paused")],
  ["stopping", msg("Stopping")],
  ["complete", msg("Queue complete")],
]);
export const interruptionPhases = new Set([
  "waiting-game", "waiting-lobby", "waiting-input", "reconnecting", "recovering-capture",
]);
export const resultPhases = new Set(["complete", "complete-away", "time-limit"]);

const emptyPreview = { image: null, cursor: null, status: null };

export function createPreview() {
  let snapshot = emptyPreview;
  const listeners = new Set();
  function publish(next) {
    if (snapshot === next) return;
    snapshot = next;
    for (const listener of listeners) listener();
  }
  return {
    getSnapshot: () => snapshot,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    update({ image, queue, ...status }) {
      const cursor = status.preview_cursor;
      const previous = snapshot.status;
      if (!image && previous && !previous.active && !status.active &&
          previous.preview_cursor === cursor && previous.queue_revision === status.queue_revision &&
          previous.delivery === status.delivery && previous.state === status.state) return;
      const replaceFrame = image || cursor === null;
      publish({
        status,
        image: replaceFrame ? image || null : snapshot.image,
        cursor: replaceFrame ? cursor ?? null : snapshot.cursor,
      });
    },
    clear: () => publish(emptyPreview),
  };
}

export class PreviewClock {
  interval = 80;
  due = null;
  sample = null;
  alignToDisplay = false;

  next({ preview_cursor, timings }, cursor, started, now) {
    const repeated = preview_cursor && preview_cursor === cursor;
    const previous = this.sample;
    const continuous = previous && timings && previous.capture_started === timings.capture_started;
    if (repeated) {
      this.interval = Math.min(this.interval * 2, 250);
    } else {
      const frames = continuous && timings.used - previous.used;
      const elapsed = continuous && timings.sample_time - previous.sample_time;
      this.interval = frames > 0 && elapsed > 0
        ? Math.max(50, Math.min(250, elapsed * 1000 / frames))
        : 80;
      this.sample = timings;
    }
    const drift = this.due == null ? 0 : started - this.due;
    if (!continuous || repeated || this.interval >= 100) this.alignToDisplay = false;
    else if (drift > 20) this.alignToDisplay = true;
    const anchor = !repeated && continuous && Math.abs(drift) < this.interval / 2
      ? this.due : started;
    this.due = Math.max(now + 16, anchor + this.interval);
    return this.due;
  }
}

export function sessionSnapshot(status, page) {
  const hideAction = page !== "session" && status.active && status.phase === "playing"
    && !status.failed && !status.paused && !status.selection;
  return JSON.stringify({
    ...status,
    state: hideAction ? undefined : status.state,
    queue: status.queue_revision ? undefined : status.queue,
    recording: page === "logs" ? status.recording : undefined,
  });
}
