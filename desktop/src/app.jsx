import React, {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createRoot } from "react-dom/client";
import { stringify } from "smol-toml";
import {
  FolderOpen,
  CircleAlert,
  Plus,
  Check,
  LoaderCircle,
  Monitor,
  PanelLeft,
  Pause,
  Power,
  RotateCcw,
  Square,
  X,
  Gamepad2,
} from "lucide-react";
import { Button } from "../ui/Button";
import { AppSidebar } from "./app-sidebar";
import { Checkbox } from "../ui/Checkbox";
import { Debug } from "./debug-view";
import { IconButton } from "../ui/IconButton";
import { Logs } from "./logs-view";
import { SettingsContent, SettingsPanel, Playstyles } from "./workspace";
import { History } from "./history-view";
import { Profile, gameModeLabel, gameModes, readProfile } from "./profile";
import { Dropdown } from "./dropdown";
import { errorMessage } from "./error-message";
import { Calibration } from "./calibration";
import { FilePickerProvider, useFileRequests } from "./file-picker";
import { Select, SelectTrigger, SelectPopup, SelectItem } from "../ui/Select";
import { Select as SelectPrimitive } from "@base-ui/react/select";
import { Dialog } from "../ui/Dialog";

import { Integrations } from "./integrations";
import { TrophyPush } from "./trophy-push";
import { QueueDock } from "./queue-dock";
import { DashboardBanner, QueueSummary } from "./dashboard";
import { DisplayNameForm, Welcome } from "./display-name";
import { playerTag, queueMoveLimit, reorderByTrophies, standings, trophyPositions } from "../roster.cjs";
import { palettes, themeOptions } from "../themes.cjs";
import { createPreview, PreviewClock, interruptionPhases, resultPhases, sessionLabels, sessionSnapshot } from "./session-state";
import { LanguagePicker } from "./language-picker";
import { sessionText, queueProgress } from "./i18n/session";
import { applyLanguage, brawlerName, language, languages, loadLanguage, msg, systemLanguage, t } from "./i18n";

const defaultProfile =
  'default_playstyle = "balanced"\n\n[[queue]]\nbrawler = ""\nmatches = 0\n';
const deviceStates = new Map([
  ["unauthorized", [msg("Unauthorized"), msg("Approve USB debugging on the device. Open the device list to check authorization.")]],
  ["authorizing", [msg("Authorizing"), msg("Waiting for Android to authorize this computer.")]],
  ["connecting", [msg("Connecting"), msg("ADB is connecting to the selected device.")]],
  ["no permissions", [msg("Access denied"), msg("Grant this computer access to the Android device.")]],
]);
const themeLabels = {
  system: msg("System"), light: msg("Light"), dark: msg("Dark"), ember: msg("Ember"), ocean: msg("Ocean"),
  forest: msg("Forest"), plum: msg("Plum"), amber: msg("Amber"), christmas: msg("Christmas"),
};
function useMedia(query) {
  const media = useMemo(() => window.matchMedia(query), [query]);
  const [matches, setMatches] = useState(media.matches);
  useEffect(() => {
    const update = () => setMatches(media.matches);
    media.addEventListener("change", update);
    update();
    return () => media.removeEventListener("change", update);
  }, [media]);
  return matches;
}

function App() {
  const api = useFileRequests();
  const [page, setPage] = useState("session"),
    [sidebar, setSidebar] = useState(true);
  const sidebarButton = useRef(null);
  const restoreSidebarFocus = useRef(false);
  useLayoutEffect(() => {
    if (restoreSidebarFocus.current) {
      sidebarButton.current?.focus({ preventScroll: true });
      restoreSidebarFocus.current = false;
    }
  }, [sidebar]);
  const sidebarToggle = {
    ref: sidebarButton,
    "aria-keyshortcuts": "Control+b Meta+b",
    "aria-expanded": sidebar,
    "aria-controls": sidebar ? "app-sidebar" : undefined,
    onClick: () => {
      restoreSidebarFocus.current = true;
      setSidebar(!sidebar);
    },
  };
  const [profile, setProfile] = useState(defaultProfile),
    [name, setName] = useState("Default profile");
  const [savedProfile, setSavedProfile] = useState(null);
  const [previousPushProfile, setPreviousPushProfile] = useState(null);
  const saved = savedProfile === profile;
  const [displayName, setDisplayName] = useState();
  const [minimized, setMinimized] = useState(false);
  const [showTimings, setShowTimings] = useState(false);
  const [hidden, setHidden] = useState(() => document.hidden);
  const background = minimized || hidden;
  const [theme, setTheme] = useState(null);
  const [system, setSystem] = useState(systemLanguage);
  const [languagePreference, setLanguagePreference] = useState("");
  const activeLanguage = language();
  const [sidebarDancer, setSidebarDancer] = useState(false);
  const systemDark = useMedia("(prefers-color-scheme: dark)");
  const reducedMotion = useMedia("(prefers-reduced-motion: reduce)");
  const resolvedTheme =
    theme === "system" ? (systemDark ? "dark" : "light") : theme;
  const lightChrome = resolvedTheme === "light" && displayName !== "";
  const [settingsTab, setSettingsTab] = useState("device");
  const [roster, setRoster] = useState(null);
  const [editing, setEditing] = useState(null);
  const [editorFocus, requestEditorFocus] = useState(0);
  const [profileSource, setProfileSource] = useState(false);
  const [serial, setSerial] = useState(""),
    [address, setAddress] = useState(""),
    [devices, setDevices] = useState(),
    [picker, setPicker] = useState(false),
    [deviceScan, setDeviceScan] = useState(null),
    [deviceError, setDeviceError] = useState(null);
  const [manualAddress, setManualAddress] = useState(false);
  const deviceTrigger = useRef(null);
  const addressField = useRef(null);
  const deviceRequest = useRef(null);
  const [status, setStatus] = useState({});
  const [preview] = useState(createPreview);
  const [previewFrozen, setPreviewFrozen] = useState(false);
  const streamPreview = page === "debug" && !previewFrozen;
  const [points, setPoints] = useState([]),
    [capture, setCapture] = useState(null);
  const [error, setError] = useState(""),
    [statusError, setStatusError] = useState(""),
    [dismissedStatusError, setDismissedStatusError] = useState(""),
    [busy, setBusy] = useState(false),
    [starting, setStarting] = useState(false);
  const hydrated = useRef(false);
  const workspace = useRef({
    profile: defaultProfile,
    name: "Default profile",
  });
  const [quitting, setQuitting] = useState(false);
  const [closeError, setCloseError] = useState("");
  const sessionQueue = useRef(null),
    statusSnapshot = useRef(null),
    working = useRef(false),
    lastFailure = useRef(null);
  function accept(response) {
    const {
      image, frame_id, frame_live, frame_stale, frame_age_ms, preview_cursor,
      compact_preview, ms, timings, delivery, ...s
    } = response;
    if (s.queue_revision && !Array.isArray(s.queue) && sessionQueue.current?.revision !== s.queue_revision) return;
    if (streamPreview) preview.update(response);
    const snapshot = sessionSnapshot(s, page);
    if (snapshot === statusSnapshot.current) return false;
    statusSnapshot.current = snapshot;
    if (Array.isArray(s.queue)) {
      sessionQueue.current = { revision: s.queue_revision, entries: s.queue };
    } else if (s.queue_revision) {
      s.queue = sessionQueue.current.entries;
    }
    setStatus(s);
    if (s.failed && s.state !== lastFailure.current) setError(s.state);
    lastFailure.current = s.failed ? s.state : null;
    if (s.active) {
      setPicker(false);
      setManualAddress(false);
    }
  }
  function failure(e) {
    setError(errorMessage(e));
  }
  async function saveDisplayName(displayName) {
    setDisplayName(await api("saveDisplayName", { displayName }));
  }
  function changeLanguage(preference) {
    task(async () => {
      const catalog = await loadLanguage(preference, system,
        resolved => api("setLanguage", { language: preference, resolved }));
      applyLanguage(catalog);
      setLanguagePreference(preference);
    });
  }
  function changeSidebarDancer(enabled) {
    task(async () => {
      setSidebarDancer(enabled);
      try {
        await api("setSidebarDancer", { enabled });
      } catch (error) {
        setSidebarDancer(!enabled);
        throw error;
      }
    });
  }
  async function task(fn) {
    if (working.current) return;
    working.current = true;
    setBusy(true);
    setError("");
    try {
      return await fn();
    } catch (e) {
      failure(e);
    } finally {
      working.current = false;
      setBusy(false);
    }
  }
  function restored(p) {
    if (p) {
      hydrated.current = true;
      const restoredProfile = readProfile(p.profile);
      setProfile(restoredProfile.migrated ? stringify(restoredProfile.doc) : p.profile);
      setName(p.name);
      setEditing(null);
      setPreviousPushProfile(null);
    }
  }
  function editProfile(value) {
    hydrated.current = true;
    setProfile(value);
    setPreviousPushProfile(null);
  }
  async function loadCalibration(screenshot) {
    const image = new Image();
    image.src = screenshot.url;
    try {
      await image.decode();
    } catch {
      throw Error(t("Could not read the screenshot. Choose another image."));
    }
    if (image.naturalWidth <= image.naturalHeight) {
      throw Error(t("Open a landscape screenshot of the game."));
    }
    setCapture(screenshot);
    setPoints([]);
  }
  async function saveAndClose() {
    setQuitting(true);
    setCloseError("");
    try {
      await api("closeReady", {
        workspace: hydrated.current ? workspace.current : null,
      });
    } catch (e) {
      setQuitting(false);
      setCloseError(errorMessage(e));
    }
  }
  useEffect(() => {
    api("init")
      .then(async (v) => {
        const preferred = systemLanguage(v.systemLanguages);
        const preference = Object.hasOwn(languages, v.language) ? v.language : "";
        try {
          applyLanguage(await loadLanguage(preference, preferred, resolved => api("loadLanguage", { resolved })));
          setLanguagePreference(preference);
        } catch (error) {
          failure(error);
          setLanguagePreference("en");
        }
        setSystem(preferred);
        setTheme(themeOptions.includes(v.theme) ? v.theme : "dark");
        setSidebarDancer(v.sidebarDancer);
        setSerial(v.device);
        setAddress(v.deviceAddress);
        setRoster({ tag: v.rosterTag, roster: v.roster });
        setDisplayName(v.displayName);
        setMinimized(v.minimized);
        if (v.profile !== null) restored(v);
        hydrated.current = true;
        if (v.calibration) {
          setPage("calibration");
          loadCalibration(v.calibration).catch(failure);
        }
      })
      .catch((error) => {
        failure(error);
        setDisplayName(null);
      });
  }, []);
  useLayoutEffect(() => {
    if (!resolvedTheme) return;
    const root = document.documentElement;
    const palette = palettes[resolvedTheme];
    root.classList.toggle("dark", resolvedTheme !== "light");
    root.dataset.palette = resolvedTheme;
    for (const [key, value] of Object.entries(palette)) {
      if (key === "label") continue;
      const token = key.replace(/[A-Z]/g, (letter) => "-" + letter.toLowerCase());
      root.style.setProperty("--palette-" + token, value);
    }
    api("theme", { preference: theme, resolved: resolvedTheme }).catch(failure);
  }, [theme, resolvedTheme, api]);
  useLayoutEffect(() => {
    api("windowChrome", {
      light: lightChrome,
      labels: { minimize: t("Minimize"), maximize: t("Maximize"), restore: t("Restore"), close: t("Close") },
    }).catch(failure);
  }, [lightChrome, activeLanguage, api]);
  useLayoutEffect(() => {
    workspace.current = { profile, name };
    if (!hydrated.current) return;
    api("remember", { profile, name }).catch(failure);
  }, [profile, name]);
  useEffect(() => window.alyp.onClosing(saveAndClose), []);
  useEffect(() => window.alyp.onMinimized(setMinimized), []);
  useEffect(() => {
    const sync = () => setHidden(document.hidden);
    document.addEventListener("visibilitychange", sync);
    sync();
    return () => document.removeEventListener("visibilitychange", sync);
  }, []);
  useEffect(() => window.alyp.onWorkspaceError(failure), []);
  useEffect(() => {
    preview.clear();
    setPreviewFrozen(false);
  }, [page, serial, background]);
  useEffect(() => {
    if (background || displayName === undefined || displayName === "" || (!serial && !status.active)) return;
    let done = false, timer, animation, clock;
    const onFrame = () => {
      if (done) return;
      if (performance.now() + 1 >= clock.due) poll();
      else animation = requestAnimationFrame(onFrame);
    };
    const poll = async () => {
      if (done) return;
      const started = performance.now();
      let delay = 1000, live = false;
      try {
        if (!working.current) {
          const cursor = preview.getSnapshot().cursor;
          const s = await api("state", {
            serial,
            preview: streamPreview,
            cursor,
            queue_revision: sessionQueue.current?.revision,
          });
          if (!done) {
            setStatusError("");
            setDismissedStatusError("");
            if (accept(s) === false && !s.active) delay = 2000;
            live = streamPreview && (s.frame_live ?? Boolean(s.active && !s.paused));
            if (live) {
              clock ??= new PreviewClock();
              clock.next(s, cursor, started, performance.now());
            }
          }
        }
      } catch (e) {
        delay = 2000;
        if (!done) {
          setStatusError(errorMessage(e));
        }
      } finally {
        if (!live) clock = null;
        if (!done) {
          if (clock?.alignToDisplay) animation = requestAnimationFrame(onFrame);
          else timer = setTimeout(poll, clock ? Math.ceil(clock.due - performance.now()) : delay);
        }
      }
    };
    timer = setTimeout(poll, streamPreview ? 0 : 250);
    return () => {
      done = true;
      clearTimeout(timer);
      cancelAnimationFrame(animation);
    };
  }, [status.active, page, serial, background, displayName, streamPreview]);
  async function scanDevices(cmd = "devices", { discover = true, quiet = false } = {}) {
    if (working.current || (deviceRequest.current && (quiet || !deviceRequest.current.quiet))) return;
    const request = { quiet };
    deviceRequest.current = request;
    const target = address.trim();
    if (!quiet) {
      setDeviceScan(cmd);
      setDeviceError(null);
    }
    try {
      const found = await api(cmd, { address: target, serial, discover, background: quiet });
      if (deviceRequest.current !== request) return;
      const visible = Object.entries(found).filter(([, state]) => state !== "offline");
      setDevices(old => old && Object.keys(old).length === visible.length &&
        visible.every(([key, value]) => old[key] === value) ? old : Object.fromEntries(visible));
      if (quiet) setDeviceError(old => old?.command === "devices" ? null : old);
      const usable = Object.keys(found).filter((k) => found[k] === "device");
      if (cmd === "connect" && found[target] === "device") {
        selectDevice(target);
        setPicker(false);
        setManualAddress(false);
        api("rememberDevice", { device: target, deviceAddress: target }).catch(
          failure,
        );
      } else setSerial((old) => old || (usable.length === 1 ? usable[0] : ""));
    } catch (error) {
      if (deviceRequest.current !== request) return;
      if (cmd === "devices") setDevices(null);
      const message = errorMessage(error);
      setDeviceError(old => old?.command === cmd && old.message === message ? old : { command: cmd, message });
    } finally {
      if (deviceRequest.current === request) {
        deviceRequest.current = null;
        if (!quiet) setDeviceScan(null);
      }
    }
  }
  function selectDevice(device) {
    if (device === serial) return;
    sessionQueue.current = null;
    statusSnapshot.current = null;
    const previousFailure = lastFailure.current;
    if (previousFailure) setError((message) => message === previousFailure ? "" : message);
    lastFailure.current = null;
    preview.clear();
    setStatus({});
    setStatusError("");
    setDismissedStatusError("");
    setSerial(device);
  }
  function start() {
    if (!serial) return;
    task(async () => {
      setStarting(true);
      lastFailure.current = null;
      try {
        const s = await api("start", { serial, profile });
        preview.clear();
        accept(s);
        setPicker(false);
        setManualAddress(false);
      } catch (cause) {
        const message = errorMessage(cause);
        const reason = /^timed out\.?$/i.test(message) ? t("The request timed out.") : message;
        throw new Error(t("Couldn’t start the session. {reason}", { reason }), { cause });
      } finally {
        setStarting(false);
      }
    });
  }
  function go(p, source = false) {
    if (p === "profile") setProfileSource(source);
    setPage(p);
    setPicker(false);
    setManualAddress(false);
  }
  function save(cmd) {
    task(async () => {
      const v = await api(cmd, {
        profile: parsed.migrated ? stringify(parsed.doc) : profile,
        points,
        name,
      });
      if (v) {
        restored(v);
        if (cmd === "calibrate") {
          setSavedProfile(v.profile);
          go("profile");
        }
      }
    });
  }
  function saveProfile() {
    task(async () => {
      await api("saveProfile", { profile, name });
      setSavedProfile(profile);
    });
  }
  const shortcut = React.useEffectEvent((event) => {
    if (event.defaultPrevented || event.isComposing || event.repeat || event.shiftKey || event.altKey ||
        !(event.ctrlKey || event.metaKey) || !displayName || busy || quitting || picker ||
        document.querySelector('[role="dialog"], [role="alertdialog"], [role="listbox"]')) return;
    switch (event.key.toLowerCase()) {
      case "f": {
        const search = document.querySelector('main input[type="search"]:enabled:not([inert] *)');
        if (!search) return;
        search.focus();
        search.select();
        break;
      }
      case "s":
        if (page !== "profile" && !(page === "settings" && settingsTab === "device")) return;
        saveProfile();
        break;
      case ",":
        go("settings");
        break;
      case "b":
        sidebarToggle.onClick();
        break;
      default: return;
    }
    event.preventDefault();
  });
  useEffect(() => {
    const handle = (event) => shortcut(event);
    document.addEventListener("keydown", handle);
    return () => document.removeEventListener("keydown", handle);
  }, []);
  const parsed = useMemo(() => readProfile(profile), [profile, activeLanguage]);
  const profileName = name === "Default profile" ? t("Default profile")
    : name === "Restored workspace" ? t("Restored workspace") : name;
  const draftQueue = useMemo(
    () => (parsed.error ? [] : (parsed.doc?.queue ?? [{}])),
    [parsed],
  );
  const profileTag = parsed.doc?.player_tag;
  const [profileRoster, setProfileRoster] = useState(null);
  const account = playerTag(profileTag);
  useEffect(() => {
    if (!account || account === roster?.tag) return;
    let current = true;
    api("cachedRoster", { tag: account }).then((saved) => {
      if (current) setProfileRoster(saved);
    }).catch((error) => { if (current) failure(error); });
    return () => { current = false; };
  }, [account, roster, api]);
  const stats = useMemo(
    () => standings(account && roster?.tag !== account ? profileRoster : roster, profileTag),
    [account, profileRoster, roster, profileTag],
  );
  const trophySlots = useMemo(
    () => trophyPositions(draftQueue, stats),
    [draftQueue, stats],
  );
  const queue = (status.active && status.queue) || draftQueue;
  const deviceState = devices?.[serial];
  const visibleDevice = deviceState || status.active ? serial : "";
  const deviceReady = deviceState === "device";
  const checkingDevice = devices === undefined;
  useEffect(() => {
    if (
      page !== "session" || background || displayName === undefined || displayName === "" ||
      status.active || busy || deviceScan || manualAddress
    ) return;
    if (checkingDevice) {
      scanDevices();
      return;
    }
    const delay = devices === null ? 15000 : picker ? 2000 : deviceReady ? 12000 : 5000;
    let active = true;
    let timer = setTimeout(refresh, delay);
    async function refresh() {
      clearTimeout(timer);
      if (!deviceRequest.current) {
        await scanDevices("devices", { discover: !deviceReady || picker, quiet: true });
      }
      if (active) timer = setTimeout(refresh, delay);
    }
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      clearTimeout(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [page, background, displayName, status.active, busy, deviceReady, deviceScan, devices, manualAddress, picker, serial, address]);
  const profileIssue = parsed.error
    ? t("Fix the profile in Brawlers.")
    : parsed.issue;
  let setupIssue = profileIssue;
  if (!deviceReady) {
    if (checkingDevice) setupIssue = t("Checking connected devices…");
    else if (devices === null) setupIssue = t("Couldn’t check Android devices.");
    else if (!serial) setupIssue = Object.keys(devices).length
      ? t("Select an Android device to start.") : t("No Android device connected.");
    else if (!deviceState) setupIssue = t("Reconnect the selected device or choose another.");
    else setupIssue = deviceStates.has(deviceState)
      ? t(deviceStates.get(deviceState)[1])
      : t("ADB reports {state}. Start Android normally or choose another device.", { state: deviceState });
  }
  const queueEntry = status.phase === "returning-lobby"
    ? null : queue[status.active ? (status.queue_index ?? 0) : 0];
  const activeGameMode = status.active && status.game_mode !== "auto"
    ? gameModeLabel(status.game_mode)
    : null;
  const phaseLabel = status.active && sessionLabels.has(status.phase) ? t(sessionLabels.get(status.phase)) : null;
  const sessionLocked = busy || status.phase === "stopping";
  const pendingSelection = status.active && !status.paused && status.phase !== "stopping"
    ? status.selection
    : null;
  const sessionMessage = pendingSelection
    ? t("Select {brawler} in Brawl Stars and return to the lobby.", { brawler: brawlerName(pendingSelection.brawler) })
    : status.failed || status.state === "Ready" || (status.active && status.phase === "selection")
      ? null
      : sessionText(status.state);
  const sessionResult = !status.active && !starting && resultPhases.has(status.phase)
    ? sessionMessage : null;
  const dashboardNotice = status.active ? sessionMessage
    : setupIssue || (!starting && !sessionResult ? sessionMessage : null);
  const barMessage = (pendingSelection || page !== "debug" && interruptionPhases.has(status.phase))
    && sessionMessage !== phaseLabel ? sessionMessage : null;
  const sessionActions = status.active && (
    <div className="bot-actions" role="group" aria-label={t("Session controls")}>
      <Button
        variant="outline"
        size="sm"
        disabled={sessionLocked}
        onClick={() => task(async () => {
          accept(await api("pause", { enabled: !status.paused }));
        })}
      >
        {status.paused ? <RotateCcw /> : <Pause />}
        {status.paused ? t("Resume") : t("Pause")}
      </Button>
      <Button
        variant="destructive-outline"
        size="sm"
        disabled={sessionLocked}
        onClick={() => task(async () => accept(await api("stop")))}
      >
        <Square />
        {t("Stop")}
      </Button>
    </div>
  );
  const confirmBrawler = pendingSelection && (
    <Button
      size="sm"
      className="confirm-brawler"
      disabled={sessionLocked}
      aria-describedby="session-state-detail"
      onClick={() => task(async () => {
        accept(await api("confirmSelection", { id: pendingSelection.id }));
      })}
    >
      {t("Confirm {brawler}", { brawler: brawlerName(pendingSelection.brawler) })}
    </Button>
  );
  function saveQueue(rows, nextSelection) {
    if (status.active || busy || parsed.error) return;
    editProfile(stringify({ ...parsed.doc, queue: rows }));
    setEditing(nextSelection);
  }
  function moveQueue(from, to) {
    if (from === to || !draftQueue[from] || !draftQueue[to] || Math.max(from, to) >= queueMoveLimit(draftQueue)) return;
    const selected = draftQueue[editing];
    const rows = [...draftQueue];
    rows.splice(to, 0, rows.splice(from, 1)[0]);
    const selection = rows.indexOf(selected);
    saveQueue(rows, selection >= 0 ? selection : null);
  }
  function sortQueue(direction) {
    const ordered = reorderByTrophies(
      draftQueue,
      trophySlots,
      direction,
      editing,
    );
    if (ordered.rows.some((row, index) => row !== draftQueue[index])) {
      saveQueue(ordered.rows, ordered.selection);
    }
  }
  function removeQueue(index) {
    saveQueue(
      draftQueue.filter((_, i) => i !== index),
      index === editing
        ? null
        : editing !== null && editing > index
          ? editing - 1
          : editing,
    );
  }
  function openQueue() {
    return task(async () => restored(await api("openProfile")));
  }
  function loadQueue() {
    return task(async () => {
      const result = await api("loadQueue");
      if (!result) return;
      if (result.queue) {
        if (parsed.error)
          throw Error(
            t("Fix the current TOML profile before importing a Pyla queue."),
          );
        editProfile(stringify({ ...parsed.doc, queue: result.queue }));
        setEditing(null);
      } else {
        restored(result);
      }
    });
  }
  function selectEntry(index) {
    setEditing(index);
    requestEditorFocus((count) => count + 1);
  }
  function editQueueEntry(index) {
    if (index === null) {
      if (editing !== null) document.getElementById("queue-entry-" + editing)?.focus();
      setEditing(null);
      return;
    }
    selectEntry(index);
    go("profile");
  }
  const deviceIds = Object.keys(devices ?? {});
  const addressError = deviceError?.command === "connect" ? deviceError : null;
  const deviceMenu = (
    <Dialog
      title={t("Connect by address")}
      className="device-dialog"
      finalFocus={deviceTrigger}
      initialFocus={addressField}
      onClose={() => setManualAddress(false)}
    >
      {addressError && (
        <p id="adb-address-error" className="error" role="alert">
          {addressError.message}
        </p>
      )}
      <form
        className="device-address"
        onSubmit={(event) => {
          event.preventDefault();
          if (deviceScan || busy || status.active || !address.trim()) return;
          const match = /^(?:[A-Za-z0-9][A-Za-z0-9.-]*|\[[0-9a-fA-F:]+\]):([0-9]{1,5})$/.exec(address.trim());
          if (!match || Number(match[1]) < 1 || Number(match[1]) > 65535) {
            setDeviceError({
              command: "connect",
              invalid: true,
              message: match ? t("Enter a port between 1 and 65535.") : t("Enter a host and port, such as 127.0.0.1:5555."),
            });
            addressField.current?.focus();
            return;
          }
          scanDevices("connect");
        }}
      >
        <label htmlFor="adb-address">{t("ADB address")}</label>
        <input
          id="adb-address"
          ref={addressField}
          placeholder={t("host:port")}
          value={address}
          disabled={deviceScan === "connect" || busy || status.active}
          spellCheck={false}
          aria-invalid={addressError?.invalid || undefined}
          aria-describedby={addressError ? "adb-address-error" : undefined}
          onChange={(e) => {
            setAddress(e.target.value);
            if (addressError) setDeviceError(null);
          }}
        />
        <Button
          variant="outline"
          size="sm"
          className="device-connect"
          type="submit"
          disabled={!!deviceScan || busy || !address.trim() || status.active}
        >
          {deviceScan === "connect" ? t("Connecting…") : t("Connect")}
        </Button>
      </form>
    </Dialog>
  );
  return (
    <>
      {displayName === "" && <Welcome onSave={saveDisplayName} />}
      {displayName !== undefined && displayName !== "" && <div
        className="shell"
        aria-busy={busy || quitting}
        inert={quitting}
      >
        {sidebar && <AppSidebar
          page={page === "roster" ? "playstyles" : page}
          navigate={go}
          toggle={sidebarToggle}
          background={background}
          onError={failure}
          showDancer={sidebarDancer && !background && !reducedMotion}
        />}
        <main
          className="workspace"
          data-page={page}
        >
          <header>
            {!sidebar && (
              <IconButton
                icon={PanelLeft}
                label={t("Show sidebar")}
                {...sidebarToggle}
              />
            )}
          </header>
          {page !== "session" && status.active && (
            <section className="session-bar" aria-label={t("Active session")}>
              <div className="session-summary">
                <button
                  className="session-link"
                  aria-label={t("Open session dashboard")}
                  title={brawlerName(queueEntry?.brawler) || serial}
                  onClick={() => go("session")}
                >
                  {brawlerName(queueEntry?.brawler) || serial || t("Session")}
                </button>
                <div className="session-bar-status" id="session-state-detail" role="status">
                  {barMessage || phaseLabel || t("Running")}
                </div>
              </div>
              {confirmBrawler}
              {sessionActions}
            </section>
          )}
          {(error || (statusError && statusError !== dismissedStatusError)) && (
            <div className="workspace-error">
              <CircleAlert aria-hidden="true" />
              <span role="alert">{sessionText(error || statusError)}</span>
              <IconButton
                icon={X}
                label={t("Dismiss error")}
                onClick={() => {
                  if (error) setError("");
                  else setDismissedStatusError(statusError);
                }}
              />
            </div>
          )}
          {page === "session" ? (
            <section
              className="page dashboard"
              tabIndex={0}
              aria-label={t("Dashboard controls")}
            >
              <DashboardBanner theme={resolvedTheme} displayName={displayName} entry={queueEntry} status={status} />
              <div className="dashboard-desk">
                <QueueSummary queue={queue} entry={queueEntry} status={status}
                  profile={parsed.doc} stats={stats} gameMode={activeGameMode} />
                <div className="dashboard-controls">
                  <Select
                    modal={false}
                    open={picker}
                    onOpenChange={(open) => {
                      setPicker(open);
                      if (open && !deviceScan) scanDevices();
                    }}
                    value={visibleDevice ? "device:" + visibleDevice : null}
                    disabled={!!status.active}
                    onValueChange={(value) => {
                      if (value === "add") {
                        setDeviceError(null);
                        setManualAddress(true);
                      } else if (value?.startsWith("device:")) {
                        const device = value.slice(7);
                        selectDevice(device);
                        api("rememberDevice", { device }).catch(failure);
                      }
                    }}
                  >
                    <SelectTrigger
                      ref={deviceTrigger}
                      className="dashboard-device-picker"
                      aria-label={t("Select Android device")}
                      aria-describedby={!deviceReady && dashboardNotice ? "selected-android-device session-state-detail" : "selected-android-device"}
                    >
                      <Monitor aria-hidden="true" />
                      <span id="selected-android-device" title={visibleDevice || undefined}>
                        {visibleDevice || t("Select device")}
                      </span>
                    </SelectTrigger>
                    <SelectPopup>
                      <SelectPrimitive.Group className="device-options" aria-label={t("Android devices")}>
                        {deviceIds.map((id) => {
                          const state = devices[id];
                          return (
                            <SelectItem
                              key={id}
                              value={"device:" + id}
                              label={id}
                              disabled={state !== "device"}
                            >
                              <span className="device-option">
                                <Monitor aria-hidden="true" />
                                <span title={id}>{id}</span>
                                {state !== "device" && (
                                  <small>
                                    {deviceStates.has(state) ? t(deviceStates.get(state)[0]) : state}
                                  </small>
                                )}
                              </span>
                            </SelectItem>
                          );
                        })}
                        {deviceError?.command === "devices" && (
                          <p className="error" role="alert">
                            {deviceError.message}
                          </p>
                        )}
                        <SelectItem value="add" label={t("Add by address")}>
                          <span className="device-option">
                            <Plus aria-hidden="true" /> {t("Add by address")}
                          </span>
                        </SelectItem>
                      </SelectPrimitive.Group>
                    </SelectPopup>
                  </Select>
                  {manualAddress && deviceMenu}
                  {status.active ? sessionActions : (
                    <div className="bot-actions">
                      <div className="dashboard-game-mode">
                        <Dropdown
                          label={t("Game mode")}
                          icon={Gamepad2}
                          value={parsed.doc?.game_mode ?? "auto"}
                          options={gameModes.map(([mode, label]) => [mode, t(label)])}
                          disabled={busy || Boolean(parsed.error)}
                          onChange={(game_mode) =>
                            editProfile(stringify({ ...parsed.doc, game_mode }))
                          }
                        />
                      </div>
                      <Button
                        size="sm"
                        className="start-session"
                        disabled={
                          busy ||
                          deviceScan === "connect" ||
                          Boolean(setupIssue)
                        }
                        aria-describedby={
                          dashboardNotice ? "session-state-detail" : undefined
                        }
                        aria-busy={starting}
                        onClick={start}
                      >
                        {starting ? (
                          <><LoaderCircle className="motion-safe:animate-spin" /> {t("Starting…")}</>
                        ) : (
                          <><Power /> {t("Start")}</>
                        )}
                      </Button>
                    </div>
                  )}
                </div>
                <div className="dashboard-feedback">
                  {sessionResult && <p className="session-result" role="status">{sessionResult}</p>}
                  {(phaseLabel || dashboardNotice) && (
                    <div id="session-state-detail" role="status">
                      {phaseLabel && !pendingSelection && phaseLabel !== dashboardNotice && (
                        <strong>{phaseLabel}</strong>
                      )}
                      {dashboardNotice && <p>{dashboardNotice}</p>}
                    </div>
                  )}
                  {!status.active && !deviceReady && !checkingDevice && (
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy || Boolean(deviceScan)}
                      onClick={() => scanDevices()}
                    >
                      <RotateCcw />
                      {t("Refresh devices")}
                    </Button>
                  )}
                  {!status.active && profileIssue && (
                    <div className="session-recovery">
                      {setupIssue !== profileIssue && (
                        <p className="hint">{profileIssue}</p>
                      )}
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() => {
                          if (parsed.error) go("profile", true);
                          else if (!draftQueue.length) go("profile");
                          else editQueueEntry(parsed.issueIndex);
                        }}
                      >
                        {parsed.error ? t("Edit TOML source") : draftQueue.length ? t("Edit queue") : t("Choose a brawler")}
                      </Button>
                    </div>
                  )}
                  {confirmBrawler}
                </div>
              </div>
            </section>
          ) : page === "debug" ? (
            !background && <Debug openDashboard={() => go("session")}
              frozen={previewFrozen} setFrozen={setPreviewFrozen}
              serial={deviceReady ? serial : null} profile={profile}
              {...{ preview, status, statusError, task, api, showTimings, setShowTimings }} />
          ) : page === "settings" ? (
            <section className="page settings-page">
              <h1>{t("Settings")}</h1>
              <nav className="settings-tabs" aria-label={t("Settings sections")}>
                {[
                  ["appearance", t("Appearance")],
                  ["device", t("Device & performance")],
                  ["integrations", t("Integrations")],
                  ["data", t("Data")],
                ].map(([key, label]) => (
                  <Button
                    key={key}
                    variant="ghost"
                    aria-current={settingsTab === key ? "page" : undefined}
                    onClick={() => setSettingsTab(key)}
                  >
                    {label}
                  </Button>
                ))}
              </nav>
              <SettingsContent key={settingsTab}>
                {settingsTab === "appearance" && (
                  <div className="settings-stack">
                    <section className="box settings-card personalization-card">
                      <h2>{t("Personalization")}</h2>
                      <DisplayNameForm
                        name={displayName ?? ""}
                        onSave={saveDisplayName}
                      />
                      <label className="checkbox-label">
                        <Checkbox checked={sidebarDancer} disabled={busy} onCheckedChange={changeSidebarDancer} />
                        {t("Show sidebar dancer")}
                        {sidebarDancer && reducedMotion && <span className="muted">{t("Paused by reduced motion")}</span>}
                      </label>
                      <LanguagePicker
                        preference={languagePreference}
                        system={system}
                        disabled={busy}
                        onChange={changeLanguage}
                      />
                    </section>
                    <section className="box settings-card">
                      <h2 id="appearance-theme-label">{t("Theme")}</h2>
                      <div className="theme-options" role="radiogroup" aria-labelledby="appearance-theme-label">
                        {themeOptions.map((key) => (
                          <label
                            key={key}
                            className="theme-choice"
                            data-theme={key}
                          >
                            <input
                              type="radio"
                              name="appearance-theme"
                              checked={theme === key}
                              onChange={() => setTheme(key)}
                            />
                            <span className="theme-previews" aria-hidden="true">
                              {(key === "system" ? ["light", "dark"] : [key]).map((preview) => {
                                const sample = palettes[preview];
                                return (
                                  <span
                                    className="theme-sample"
                                    key={preview}
                                    style={{
                                      "--sample-background": sample.background,
                                      "--sample-sidebar": sample.sidebar,
                                      "--sample-card": sample.card,
                                      "--sample-foreground": sample.foreground,
                                      "--sample-primary": sample.primary,
                                      "--sample-art": `url("./wallpapers/previews/${preview}.webp")`,
                                    }}
                                  >
                                    <span className="theme-sample-nav"><i /><i /><i /></span>
                                    <span className="theme-sample-workspace"><i /><b /></span>
                                  </span>
                                );
                              })}
                            </span>
                            <span className="theme-name">
                              {t(themeLabels[key] ?? palettes[key]?.label ?? key)}
                              {theme === key && <Check aria-hidden="true" />}
                            </span>
                          </label>
                        ))}
                      </div>
                    </section>
                  </div>
                )}
                {settingsTab === "device" && (
                  <SettingsPanel
                    {...{ parsed, busy, saved }}
                    name={profileName}
                    request={api}
                    setProfile={editProfile}
                    save={saveProfile}
                    calibrate={() => go("calibration")}
                    repair={() => go("profile", true)}
                  />
                )}
                {settingsTab === "integrations" && (
                  <Integrations chooseDevice={() => {
                    go("session");
                    setPicker(true);
                    scanDevices();
                  }} request={api} {...{ profile, serial }} minimized={background} />
                )}
                {settingsTab === "data" && (
                  <div className="tools">
                    <Button variant="outline" disabled={busy} onClick={() => task(() => api("workspaceFolder"))}>
                      <FolderOpen /> {t("Open workspace folder")}
                    </Button>
                    <Button variant="outline" disabled={busy} onClick={() => task(() => api("historyFolder"))}>
                      <FolderOpen /> {t("Open history folder")}
                    </Button>
                  </div>
                )}
              </SettingsContent>
            </section>
          ) : page === "roster" ? (
            <TrophyPush key="roster" request={api} parsed={parsed} rosterOnly
              onBack={() => go("playstyles")} onRoster={snapshot => { setRoster(snapshot); go("playstyles"); }} />
          ) : page === "push" ? (
            <TrophyPush
              key="push"
              request={api}
              onRoster={setRoster}
              parsed={parsed}
              applyQueue={(value) => {
                editProfile(value);
                setPreviousPushProfile(profile);
                setEditing(null);
              }}
              undoQueue={previousPushProfile === null ? undefined : () => editProfile(previousPushProfile)}
              active={status.active}
            />
          ) : page === "playstyles" ? (
            <Playstyles stats={stats} openRoster={() => go("roster")} importStyle={() => api("importPylaStyle")} task={task} busy={busy} parsed={parsed} setProfile={editProfile} active={Boolean(status.active)} />
          ) : page === "logs" ? (
            <Logs
              request={api}
              active={Boolean(status.active)}
              minimized={background}
              busy={busy}
              exportLogs={() => task(() => api("exportLogs"))}
              logError={status.log_error}
              dropped={status.log_dropped ?? 0}
              recording={status.recording}
              openRecordings={() => task(() => api("recordingsFolder"))}
            />
          ) : page === "profile" ? (
            <Profile
              {...{ profile, parsed, busy, editing, setEditing, editorFocus, selectEntry, saved }}
              name={profileName}
              raw={profileSource}
              setRaw={setProfileSource}
              finishEditing={() => editQueueEntry(null)}
              active={Boolean(status.active)}
              stats={stats}
              move={moveQueue}
              remove={removeQueue}
              setProfile={editProfile}
              open={openQueue}
              save={saveProfile}
              exportProfile={() => save("save")}
            />
          ) : page === "calibration" ? (
            <Calibration
              {...{ capture, points, setPoints, busy }}
              back={() => go("settings")}
              open={() =>
                task(async () => {
                  const v = await api("image");
                  if (v) await loadCalibration(v);
                })
              }
              save={() => save("calibrate")}
            />
          ) : (
            <History
              exportHistory={() => task(() => api("exportHistory"))}
              importHistory={() => task(() => api("importPylaHistory"))}
              request={api}
              busy={busy}
            />
          )}
          {(page === "session" || page === "profile") && (
            <QueueDock
              rows={queue}
              editing={page === "profile" ? editing : null}
              onEdit={editQueueEntry}
              onLoad={loadQueue}
              onManage={page === "session" ? () => go("profile") : null}
              onMove={moveQueue}
              onSort={trophySlots.length > 1 ? sortQueue : undefined}
              onRemove={page === "profile" ? removeQueue : null}
              onClear={
                page === "profile" && !parsed.error
                  ? () => saveQueue([], null)
                  : null
              }
              active={Boolean(status.active)}
              busy={busy}
              activeIndex={status.queue_index}
              progress={page === "session" && status.matches != null ? null : queueProgress(status, queue.length)}
              issue={
                !status.active &&
                (parsed.error
                  ? t("Fix the profile in Brawlers before starting.")
                  : draftQueue.length
                    ? parsed.issue
                    : null)
              }
            />
          )}
        </main>
      </div>}
      {quitting && (
        <div className="closing-overlay" role="status">
          {t("Closing…")}
        </div>
      )}
      {closeError && (
        <Dialog
          title={t("Could not save workspace")}
          className="workspace-close-error"
          onClose={() => setCloseError("")}
        >
          <div className="dialog-body">
            <p role="alert">{sessionText(closeError)}</p>
            <div className="tools closing-actions">
              <Button variant="ghost" onClick={() => setCloseError("")}>
                {t("Keep open")}
              </Button>
              <Button
                variant="destructive-outline"
                onClick={() => {
                  setQuitting(true);
                  api("discardAndClose").catch(failure);
                }}
              >
                {t("Quit without saving")}
              </Button>
              <Button onClick={saveAndClose}>{t("Try again")}</Button>
            </div>
          </div>
        </Dialog>
      )}
    </>
  );
}
createRoot(document.getElementById("root")).render(
  <FilePickerProvider>
    <App />
  </FilePickerProvider>,
);
