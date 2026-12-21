import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { rustEnvironment } from "./rust-env.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const backend = path.join(root, "backend", "applio");
const development = process.argv.includes("--dev");
const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf-8" }).trim();
try {
  for (const file of ["backend/src/main.rs", "Cargo.lock", "requirements-engine.txt"]) {
    if (!fs.existsSync(path.join(backend, file))) throw new Error(`Missing ${file}`);
  }
  const pinned = git("ls-files", "--stage", "backend/applio").match(/^160000 ([a-f0-9]+) /)?.[1];
  const actual = git("-C", backend, "rev-parse", "HEAD");
  if (!pinned) throw new Error("Backend is not registered as a submodule.");
  if (!development && pinned !== actual)
    throw new Error("Backend revision differs from the staged submodule pin.");
  const dirty = Boolean(git("-C", backend, "status", "--porcelain", "--untracked-files=normal"));
  if (!development && dirty) {
    throw new Error(
      "Backend has uncommitted source changes. Commit them in Applio and update the submodule pin.",
    );
  }
  // Build inside the pinned workspace so its lockfile and LibTorch configuration apply.
  const env = { ...rustEnvironment(), APPLIO_PORTABLE: "1", AWS_LC_SYS_USE_SYSTEM: "0" };
  const bin = path.join(root, ".venv", process.platform === "win32" ? "Scripts" : "bin");
  if (fs.existsSync(bin) && !env.VIRTUAL_ENV) {
    env.VIRTUAL_ENV = path.dirname(bin);
    env.PATH = bin + path.delimiter + env.PATH;
  }
  if (process.platform === "darwin" && process.arch === "x64") {
    // conda-forge puts the C++ headers in the environment prefix.
    const prefix = execFileSync("python3", ["-c", "import sys; print(sys.prefix)"], { env, encoding: "utf8" }).trim();
    env.LIBTORCH_INCLUDE = prefix;
    env.CPLUS_INCLUDE_PATH = [path.join(prefix, "include"), path.join(prefix, "include/torch/csrc/api/include"), env.CPLUS_INCLUDE_PATH].filter(Boolean).join(":");
  }
  env.CARGO_TARGET_DIR = path.join(backend, "target");
  execFileSync("cargo", ["build", "--release", "--locked", "--no-default-features", "--bin", "applio"], {
    cwd: backend, env, stdio: "inherit",
  });
  const exe = path.join(backend, "target", "release", process.platform === "win32" ? "applio.exe" : "applio");
  const files = {
    [path.relative(backend, exe).replaceAll("\\", "/")]: createHash("sha256")
      .update(fs.readFileSync(exe))
      .digest("hex"),
  };
  for (const file of new Set(
    git(
      "-C",
      backend,
      "ls-files",
      ...(development ? ["--cached", "--others", "--exclude-standard"] : []),
      "backend/src",
      "backend/configs",
      "backend/Cargo.toml",
      "backend/build.rs",
      "Cargo.lock",
      "Cargo.toml",
      "assets/fixtures",
      "assets/tts_voices.json",
      "requirements-engine.txt",
      "assets/config_template.json",
    ).split("\n"),
  )) {
    if (!file || file.endsWith(".gitkeep")) continue;
    if (development && !fs.existsSync(path.join(backend, file))) continue;
    files[file] = createHash("sha256")
      .update(fs.readFileSync(path.join(backend, file)))
      .digest("hex");
  }
  fs.writeFileSync(
    path.join(root, "backend", "revision.json"),
    JSON.stringify({ commit: actual, files, ...(development ? { development: true, dirty } : {}) }),
  );
  console.log(`Applio backend: ${actual}${development ? " (development working tree)" : ""}`);
} catch (error) {
  console.error(`${error.message}\nInitialize the backend with: pnpm backend:init`);
  process.exitCode = 1;
}
