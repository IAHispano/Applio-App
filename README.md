# Applio App

Voice conversion, realtime voice changing, speech synthesis, and model training in one desktop app.

[Download](https://github.com/IAHispano/Applio-App/releases) · [Documentation](https://docs.applio.org) · [Your data & privacy](YOUR_DATA.md) · [Discord](https://discord.gg/wY7gmqTyEV) · [Support](https://ko-fi.com/iahispano) · [Patreon](https://www.patreon.com/iahispano)

## Install

Download a build for Windows, macOS, or Linux. Open Applio, select **Install / Repair**, and add a voice model to get started.

## Desktop engine

The Tauri shell and local Rust API run the pinned [Applio](https://github.com/IAHispano/Applio)
engine. Conversion reuses a loaded worker. Realtime audio travels over private
binary pipes between the API and the engine. The interface uses React.
Install / Repair manages the native libraries and Python tools for optional features.
Training downloads the selected pretrained weights on first use. For offline
training, click **Prerequisites** in System Diagnostics while online to cache
all five default pairs (1.31 GB).

On Linux, setup selects ROCm 7.2 when the user has read and write access to
`/dev/kfd` and no NVIDIA GPU is detected. To choose a backend explicitly,
start the app with `UV_TORCH_BACKEND=rocm7.2`, `cu128`, or `cpu`, then run
**Install / Repair**. The app-specific `APPLIO_TORCH_CUDA` override takes precedence.

<details>
<summary>Desktop CPU benchmarks</summary>

Measured through the local HTTP and WebSocket APIs on Linux with a Ryzen 5 5600,
four CPU threads, and GPU acceleration disabled. The baseline was Applio App
`94324726`. The Rust worker came from the Linux package with Applio `f02411a`.
Both used the same Rust225 checkpoint, ContentVec, and no retrieval index.
Lower times are better.

| Workload | Python worker | Rust worker |
| --- | ---: | ---: |
| First conversion, 2.04 s clip | 8.14 s | 2.16 s |
| Same clip, median of four warm conversions | 2.85 s | 1.00 s |
| Five different clips, total after warmup | 20.35 s | 11.74 s |
| Realtime RMVPE, median per 250 ms block | 298 ms | 287 ms |
| Realtime SWIFT, median per 250 ms block | 208 ms | 198 ms |

Conversion used RMVPE. The five 48 kHz output pairs matched in length and
differed by up to 1.0 dB in RMS level. Magnitude spectrogram cosine similarity
was 0.960–0.977 (1,024-sample window, 256-sample hop). These checks do not
establish perceptual equivalence.

Realtime measurements cover the last ten of twelve mono 48 kHz blocks with
500 ms of history and 50 ms of overlap. Microphone, speaker and browser
latency are excluded.

The desktop now uses up to five realtime CPU threads on Linux and Windows.
A separate test on the same machine with CPU-only PyTorch 2.11.0 compared
the previous four-thread default with the new five-thread default. Across
24 blocks after two warmup blocks, median RMVPE time fell from 279 to 218 ms
and SWIFT from 193 to 161 ms. Both met the 250 ms budget on every measured
block with the new default. Explicit OpenMP and MKL settings take precedence.

</details>

## Development

Requires Git, Node.js 22+, pnpm 11, stable Rust, Python 3.12, FFmpeg,
and the platform's Tauri prerequisites (MSVC C++ tools and WebView2 on Windows).
Activate a Python 3.12 build environment with PyTorch 2.11.0 for LibTorch.
On Linux and Windows, install it with
`python -m pip install torch==2.11.0 --index-url https://download.pytorch.org/whl/cpu`.
On Apple Silicon, omit the index option. On Intel Macs, use a conda-forge
environment with Python 3.12 and `pytorch=2.11.0=cpu_generic*`. The desktop
installer manages an isolated conda-forge environment on Intel Macs.

```bash
git clone --recurse-submodules https://github.com/IAHispano/Applio-App.git
cd Applio-App
pnpm install
pnpm desktop:dev
```

Run `pnpm backend:init` after switching branches to sync the pinned engine.
Use `pnpm dev` for the browser UI, `node scripts/cargo.mjs test --locked -p applio-api --lib` for API tests,
`pnpm typecheck` to check types, and `pnpm format:check` to check formatting.

Build installers with `pnpm build:win`, `pnpm build:mac`, or `pnpm build:linux`
on the corresponding platform.

[MIT License](LICENSE) · [Terms of Use](TERMS_OF_USE.md) · [Security Policy](SECURITY.md) · Built on [Applio](https://github.com/IAHispano/Applio).
