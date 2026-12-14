import { build } from "esbuild";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, copyFile, cp, rename, rm } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
process.chdir(fileURLToPath(new URL(".", import.meta.url)));

const stage = await mkdtemp(path.join(process.cwd(), ".renderer-build-"));
const next = path.join(stage, "next");
const previous = path.join(stage, "previous");
let keepBackup = false;
try {
  await mkdir(next);
  await build({
    absWorkingDir: process.cwd(),
    entryPoints: ["src/app.jsx"],
    outdir: next,
    format: "esm",
    charset: "utf8",
    bundle: true,
    minify: true,
    jsx: "automatic",
    platform: "browser",
    target: ["safari18", "edge111"],
    define: { "process.env.NODE_ENV": '"production"' },
  });
  execFileSync(
    process.execPath,
    [
      "node_modules/@tailwindcss/cli/dist/index.mjs",
      "-i",
      "style.css",
      "-o",
      path.join(next, "style.css"),
      "--minify",
    ],
    { stdio: "inherit" },
  );
  for (const file of ["index.html", "brand.png", "welcome.webp", "shigure-ui-dance.gif", "snowdrifts.svg"])
    await copyFile(file, path.join(next, file));
  for (const directory of ["wallpapers", "brawlers", "flags"])
    await cp(directory, path.join(next, directory), { recursive: true });
  let backedUp = false;
  try {
    await rename("out", previous);
    backedUp = true;
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  try {
    for (let attempt = 0; ; attempt++) {
      try {
        await rename(next, "out");
        break;
      } catch (error) {
        if (process.platform !== "win32" || error.code !== "EPERM" || attempt >= 5) throw error;
        await delay(100 * (attempt + 1));
      }
    }
  } catch (error) {
    if (backedUp) {
      try {
        await rename(previous, "out");
      } catch (restoreError) {
        keepBackup = true;
        throw new AggregateError([error, restoreError], "Previous renderer is at " + previous);
      }
    }
    throw error;
  }
} finally {
  if (!keepBackup) await rm(stage, { recursive: true, force: true });
}
