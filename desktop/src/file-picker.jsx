import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { ArrowUp, File, Folder, FolderPlus, Search } from "lucide-react";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { PanelState } from "./panel-state";
import { errorMessage } from "./error-message";
import { msg, t } from "./i18n";

const host = window.alyp.request;
const rowHeight = 34;
const errorText = (error) => {
  const message = errorMessage(error);
  const messages = {
    ENOENT: msg("This path could not be found."),
    ENOTDIR: msg("This path is not a folder."),
    EACCES: msg("You do not have access to this location."),
    EPERM: msg("You do not have permission to use this location."),
    EEXIST: msg("A file or folder with this name already exists."),
    ENAMETOOLONG: msg("This path is too long."),
  };
  const known = messages[message.split(":")[0]];
  return known ? t(known) : message;
};
// Dialog titles, file types and folder names arrive in English from the host (picker.rs, window.rs).
const hostText = new Set([
  msg("Load queue"), msg("Open profile"), msg("Open screenshot"), msg("Export profile"),
  msg("Export JPEG"), msg("Import playstyle"), msg("Import Pyla history"),
  msg("Export match history"), msg("Export session logs"),
  msg("Pyla playstyle"), msg("Alyp profile or Pyla queue"), msg("TOML profile"), msg("Screenshot"),
  msg("JPEG image"), msg("CSV file"), msg("JSON file"),
  msg("Home"), msg("Desktop"), msg("Documents"), msg("Downloads"),
]);
const fromHost = text => hostText.has(text) ? t(text) : text;
const Context = createContext(null);
const selections = new Set([
  "loadQueue",
  "openProfile",
  "image",
  "save",
  "export",
  "exportHistory",
  "importPylaHistory",
  "importPylaStyle",
  "exportLogs",
]);

export function FilePickerProvider({ children }) {
  const [options, setOptions] = useState(null);
  const pending = useRef(null);
  const choose = useCallback(
    (value) =>
      new Promise((resolve) => {
        pending.current?.resolve(null);
        const request = { ...value, resolve };
        pending.current = request;
        setOptions(request);
      }),
    [],
  );
  function close(request, value) {
    if (pending.current !== request) return;
    pending.current = null;
    setOptions(null);
    request.resolve(value);
  }
  useEffect(
    () =>
      window.alyp.onClosing(() => {
        if (pending.current) close(pending.current, null);
      }),
    [],
  );
  return (
    <Context.Provider value={choose}>
      {children}
      {options && (
        <FilePicker
          key={options.title}
          options={options}
          close={(value) => close(options, value)}
        />
      )}
    </Context.Provider>
  );
}

export function useFileRequests() {
  const choose = useContext(Context);
  return useCallback(
    async (command, args = {}) => {
      if (selections.has(command)) {
        const trigger = document.activeElement;
        const options = await host("fileOptions", { command });
        const file = options.path || (await choose(options));
        if (!file) {
          requestAnimationFrame(() => {
            if (trigger?.isConnected && document.activeElement === document.body)
              trigger.focus({ preventScroll: true });
          });
          return null;
        }
        args = { ...args, path: file };
      }
      return host(command, args);
    },
    [choose],
  );
}

function FilePicker({ options, close }) {
  const [listing, setListing] = useState(null);
  const [address, setAddress] = useState(options.directory);
  const [name, setName] = useState(options.name || "");
  const [search, setSearch] = useState("");
  const [selected, setSelected] = useState(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [replacement, setReplacement] = useState(null);
  const [creating, setCreating] = useState(false);
  const [folderName, setFolderName] = useState("");
  const generation = useRef(0);
  const alive = useRef(true);
  const newFolderButton = useRef(null);
  const filename = useRef(null);
  const initialFilename = useRef(true);
  const [viewport, setViewport] = useState(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [listHeight, setListHeight] = useState(0);
  const prefix = useId();
  const rows = useMemo(() => {
    const query = search.toLocaleLowerCase("en");
    const entries = listing?.entries ?? [];
    return query
      ? entries.filter((item) => item.name.toLowerCase().includes(query))
      : entries;
  }, [listing, search]);
  const selectedIndex = useMemo(
    () => selected === null ? -1 : rows.findIndex(row => row.name === selected),
    [rows, selected],
  );
  const virtual = rows.length > 100;
  const first = virtual ? Math.max(0, Math.floor(scrollTop / rowHeight) - 4) : 0;
  const end = virtual
    ? Math.min(rows.length, Math.ceil((scrollTop + listHeight) / rowHeight) + 4)
    : rows.length;
  const visibleIndices = [];
  for (let index = first; index < end; index++) visibleIndices.push(index);
  if (selectedIndex >= 0 && (selectedIndex < first || selectedIndex >= end))
    visibleIndices.push(selectedIndex);
  async function browse(directory) {
    const current = ++generation.current;
    setBusy(true);
    setError("");
    if (options.mode === "open") setName("");
    try {
      const result = await host("fileList", {
        directory,
        kind: options.kind,
        base: listing?.directory || options.directory,
      });
      if (!alive.current || current !== generation.current) return;
      setListing(result);
      setAddress(result.directory);
      setSelected(null);
      setSearch("");
      setReplacement(null);
    } catch (error) {
      if (alive.current && current === generation.current)
        setError(errorText(error));
    } finally {
      if (alive.current && current === generation.current) setBusy(false);
    }
  }
  useEffect(() => {
    alive.current = true;
    browse(options.directory);
    return () => {
      alive.current = false;
      generation.current++;
    };
  }, []);
  useLayoutEffect(() => {
    if (!viewport) return;
    const measure = () => setListHeight(viewport.clientHeight);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(viewport);
    return () => observer.disconnect();
  }, [viewport]);
  useLayoutEffect(() => {
    if (!viewport) return;
    viewport.scrollTop = 0;
    setScrollTop(0);
  }, [viewport, listing, search]);
  useEffect(() => {
    if (listing && !busy && initialFilename.current) {
      initialFilename.current = false;
      filename.current?.focus();
      filename.current?.select();
    }
  }, [listing, busy]);
  async function finish(value = name) {
    if (busy || !listing) return;
    if (replacement) {
      close(replacement);
      return;
    }
    setBusy(true);
    setError("");
    try {
      const result = await host("fileResolve", {
        directory: listing.directory,
        name: value,
        kind: options.kind,
        mode: options.mode,
      });
      if (!alive.current) return;
      if (result.directory) await browse(result.directory);
      else if (result.exists && options.mode === "save")
        setReplacement(result.path);
      else close(result.path);
    } catch (error) {
      if (alive.current) setError(errorText(error));
    } finally {
      if (alive.current) setBusy(false);
    }
  }
  function select(row) {
    if (busy) return;
    viewport?.focus({ preventScroll: true });
    setSelected(row.name);
    if (!row.directory) setName(row.name);
    setReplacement(null);
  }
  function activate(row) {
    if (busy) return;
    if (row.directory) browse(listing.directory + "/" + row.name);
    else finish(row.name);
  }
  function navigate(event) {
    if (busy) return;
    const list = event.currentTarget;
    let next;
    if (event.key === "ArrowDown")
      next = Math.min(rows.length - 1, selectedIndex + 1);
    else if (event.key === "ArrowUp") next = Math.max(0, selectedIndex - 1);
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = rows.length - 1;
    else if (event.key === "PageDown" || event.key === "PageUp") {
      const page = Math.max(1, Math.floor(list.clientHeight / rowHeight));
      const direction = event.key === "PageDown" ? 1 : -1;
      next = selectedIndex < 0
        ? 0
        : Math.max(0, Math.min(rows.length - 1, selectedIndex + direction * page));
    } else if (event.key === "Backspace" && listing?.parent) {
      event.preventDefault();
      browse(listing.parent);
      return;
    } else if (event.key === "Enter" && selectedIndex >= 0) {
      event.preventDefault();
      activate(rows[selectedIndex]);
      return;
    } else return;
    event.preventDefault();
    if (rows[next]) {
      const top = next * rowHeight;
      if (top < list.scrollTop) list.scrollTop = top;
      else if (top + rowHeight > list.scrollTop + list.clientHeight)
        list.scrollTop = top + rowHeight - list.clientHeight;
      setScrollTop(list.scrollTop);
      select(rows[next]);
    }
  }
  async function createFolder(event) {
    event.preventDefault();
    if (busy || !listing) return;
    setBusy(true);
    setError("");
    try {
      const directory = await host("fileCreate", {
        directory: listing.directory,
        name: folderName,
      });
      if (!alive.current) return;
      setCreating(false);
      setFolderName("");
      await browse(directory);
    } catch (error) {
      if (alive.current) setError(errorText(error));
    } finally {
      if (alive.current) setBusy(false);
    }
  }
  return (
    <Dialog
      title={fromHost(options.title)}
      onClose={() => close(null)}
      initialFocus={filename}
    >
      <div className="file-browser">
        <nav className="file-locations" aria-label={t("File locations")}>
          {options.locations.map((location) => (
            <Button
              variant="ghost"
              key={location.path}
              disabled={busy}
              onClick={() => browse(location.path)}
            >
              <Folder />
              {fromHost(location.name)}
            </Button>
          ))}
        </nav>
        <div className="file-content">
          <form
            className="file-address"
            onSubmit={(event) => {
              event.preventDefault();
              browse(address);
            }}
          >
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={t("Parent folder")}
              disabled={busy || !listing?.parent}
              onClick={() => browse(listing.parent)}
            >
              <ArrowUp />
            </Button>
            <input
              aria-label={t("Folder path")}
              disabled={busy}
              value={address}
              onChange={(event) => setAddress(event.target.value)}
            />
            <Button type="submit" variant="outline" disabled={busy}>
              {t("Go")}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              ref={newFolderButton}
              aria-label={t("New folder")}
              aria-expanded={creating}
              disabled={busy || !listing}
              onClick={() => setCreating(!creating)}
            >
              <FolderPlus />
            </Button>
          </form>
          <label className="file-search">
            <Search />
            <input
              type="search"
              aria-label={t("Search files")}
              disabled={busy}
              placeholder={t("Search this folder")}
              value={search}
              onChange={(event) => {
                setSearch(event.target.value);
                setSelected(null);
              }}
            />
          </label>
          {creating && (
            <form className="file-new-folder" onSubmit={createFolder}
              onKeyDown={(event) => {
                if (event.key !== "Escape" || busy) return;
                event.preventDefault();
                event.stopPropagation();
                setCreating(false);
                setFolderName("");
                newFolderButton.current?.focus();
              }}>
              <input
                autoFocus
                aria-label={t("New folder name")}
                disabled={busy}
                required
                value={folderName}
                onChange={(event) => setFolderName(event.target.value)}
              />
              <Button type="submit" variant="outline" disabled={busy}>
                {t("Create folder")}
              </Button>
            </form>
          )}
          <div
            className="file-list"
            role="listbox"
            aria-label={t("Files")}
            aria-busy={busy}
            tabIndex={0}
            aria-activedescendant={
              selectedIndex >= 0 ? prefix + selectedIndex : undefined
            }
            onKeyDown={navigate}
            onScroll={virtual ? (event) => setScrollTop(event.currentTarget.scrollTop) : undefined}
            ref={setViewport}
          >
            {busy && !listing && (
              <PanelState loading>{t("Loading files…")}</PanelState>
            )}
            {rows.length > 0 && (
              <div
                role="presentation"
                style={{
                  position: "relative",
                  height: rows.length * rowHeight,
                }}
              >
                {visibleIndices.map((index) => {
                  const row = rows[index];
                  return (
                    <div
                      id={prefix + index}
                      key={row.name}
                      role="option"
                      aria-posinset={index + 1}
                      aria-setsize={rows.length}
                      style={{
                        position: "absolute",
                        insetInline: 0,
                        top: index * rowHeight,
                        height: rowHeight,
                      }}
                      aria-selected={selected === row.name}
                      className="file-row"
                      onClick={() => select(row)}
                      onDoubleClick={() => activate(row)}
                    >
                      {row.directory ? <Folder /> : <File />}
                      <span title={row.name}>{row.name}</span>
                      {row.directory && <small className="sr-only">{t("Folder")}</small>}
                    </div>
                  );
                })}
              </div>
            )}
            {!busy && !rows.length && (
              <PanelState>
                {search
                  ? t("No matching files.")
                  : t("No matching files in this folder.")}
              </PanelState>
            )}
          </div>
        </div>
      </div>
      <form
        className="file-footer"
        onSubmit={(event) => {
          event.preventDefault();
          if (rows[selectedIndex]?.directory) activate(rows[selectedIndex]);
          else finish();
        }}
      >
        <label>
          {t("File name")}
          <input
            ref={filename}
            aria-label={t("File name")}
            disabled={busy}
            onFocus={(event) => event.target.select()}
            value={name}
            onChange={(event) => {
              setName(event.target.value);
              setSelected(null);
              setReplacement(null);
            }}
          />
        </label>
        <p className="hint">
          {fromHost(options.description)}
          {" ("}
          {options.extensions.map((extension) => "." + extension).join(", ")})
        </p>
        {error && <p role="alert">{error}</p>}
        {replacement && (
          <p role="alert">{t("This file already exists. Replace it?")}</p>
        )}
        <div className="tools file-actions">
          <Button type="button" variant="ghost" onClick={() => close(null)}>
            {t("Cancel")}
          </Button>
          <Button
            type="submit"
            disabled={busy || !listing || (!name && selectedIndex < 0)}
            variant={replacement ? "destructive" : "default"}
          >
            {replacement
              ? t("Replace file")
              : rows[selectedIndex]?.directory
                ? t("Open folder")
                : options.mode === "save"
                  ? t("Save")
                  : t("Open")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
