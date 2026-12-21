import fs from "node:fs";
import { gzipSync } from "node:zlib";
import path from "node:path";
import { fileURLToPath } from "node:url";

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const root = path.resolve(desktop, "../..");
const destination = path.join(desktop, "resources");
// This directory is generated exclusively by this script.
if (path.dirname(destination) !== desktop) throw new Error("Invalid staging destination");
fs.rmSync(destination, { recursive: true, force: true });
fs.mkdirSync(destination, { recursive: true });
fs.writeFileSync(path.join(destination, ".gitkeep"), "");

const excluded = new Set([".venv", "venv", "__pycache__", ".git"]);
function copy(relative, optional = false, filter = () => true) {
  const source = path.join(root, relative);
  if (!fs.existsSync(source)) {
    if (optional) return;
    throw new Error(`Required release resource is missing: ${relative}`);
  }
  fs.cpSync(source, path.join(destination, relative), {
    recursive: true,
    dereference: true,
    filter: (source) =>
      !source.split(path.sep).some((part) => excluded.has(part)) &&
      !(path.basename(source) === "env" && fs.existsSync(path.join(source, "pyvenv.cfg"))) &&
      !source.endsWith(".pyc") &&
      filter(path.relative(root, source).replaceAll("\\", "/")),
  });
}
for (const file of ["requirements.txt", "requirements-uvr.txt", "LICENSE", "backend/revision.json"])
  copy(file);
copy("package.json");
const engine = process.platform === "win32" ? "applio.exe" : "applio";
const worker = `backend/applio/target/release/${engine}`;
if (process.platform === "linux") {
  // linuxdeploy scans every ELF file. LibTorch belongs to the selected runtime,
  // so keep the worker compressed until the desktop host starts.
  const target = path.join(destination, worker + ".gz");
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, gzipSync(fs.readFileSync(path.join(root, worker))));
} else {
  copy(worker);
}
copy("backend/applio/requirements-engine.txt");
copy("backend/applio/LICENSE");
copy("backend/applio/assets/config_template.json");
copy("backend/applio/assets/fixtures");
copy("backend/applio/assets/tts_voices.json");
copy("uvr", false, (file) => !/\.(pth|pt|ckpt|onnx)$/.test(file));
copy("backend/python");
copy("plugins", true);
copy(
  "assets",
  false,
  (file) =>
    !/^assets\/(audios|datasets|curated-datasets|uvr-models)(\/|$)/.test(file) &&
    !/^assets\/(config\.json|demo\.)/.test(file),
);
for (const file of ["ffmpeg.exe", "ffprobe.exe", "ffmpeg", "ffprobe"]) copy(file, true);
copy("frontend/web/out");
console.log(`Node-free Tauri resources staged at ${destination}`);
