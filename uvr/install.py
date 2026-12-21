"""Install optional separation dependencies without replacing the RVC runtime."""

import importlib.metadata as metadata
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile

MODULES = (
    "onnx",
    "onnx2torch",
    "torchvision",
    "julius",
    "rotary_embedding_torch",
    "beartype",
    "ml_collections",
    "samplerate",
    "requests",
    "tqdm",
    "einops",
    "librosa",
    "torchaudio",
    "yaml",
)

# Native AMD ROCm wheels live in AMD's index, not in download.pytorch.org.
ROCM_INDEX = "https://stable.repo.amd.com/rocm/whl-next/"


def rocm_marker():
    """The gfx target and wheel index setup recorded for this venv."""
    for marker in (
        Path(sys.prefix) / ".rocm-installed",
        Path(sys.prefix) / "Lib/site-packages/torch/lib/.rocm-installed",
    ):
        try:
            data = json.loads(marker.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        if isinstance(data, dict):
            return data
    return {}


def without_vision(requirements):
    return "\n".join(
        line
        for line in requirements.splitlines()
        if not line.strip().startswith("torchvision")
    )


def local_tag(version):
    """The build suffix that ties torch and torchvision to one backend."""
    return version.split("+", 1)[1] if "+" in version else ""


def matches_backend(package, torch_version):
    try:
        installed = metadata.version(package)
    except metadata.PackageNotFoundError:
        return False
    return local_tag(installed) == local_tag(torch_version)


def ensure_dependencies():
    torch_version = metadata.version("torch")
    # onnx2torch imports torchvision, so a build for another torch runtime is a
    # hard failure rather than a package find_spec can vouch for.
    if importlib.util.find_spec("torchvision") is not None and not matches_backend(
        "torchvision", torch_version
    ):
        print("Removing torchvision built for a different torch runtime…", flush=True)
        subprocess.run(
            [sys.executable, "-m", "pip", "uninstall", "-y", "torchvision"],
            check=True,
        )
        importlib.invalidate_caches()
    audio_matches = matches_backend("torchaudio", torch_version)
    if audio_matches and all(importlib.util.find_spec(name) is not None for name in MODULES):
        return
    local = local_tag(torch_version)
    rocm = sys.platform == "win32" and local.startswith("rocm")
    marker = rocm_marker() if rocm else {}
    root = Path(__file__).resolve().parent.parent
    requirements = (root / "requirements-uvr.txt").read_text(encoding="utf-8")
    if local:
        requirements = requirements.replace(
            "torchaudio==2.11.0", f"torchaudio==2.11.0+{local}"
        )
    vision = importlib.util.find_spec("torchvision") is not None
    if vision or rocm:
        # torchvision is paired with torch by its own metadata: keep the
        # installed build, and on ROCm let the setup index choose it.
        requirements = without_vision(requirements)
    else:
        vision_version = {"2.11.0": "0.26.0", "2.7.1": "0.22.1"}.get(
            torch_version.split("+")[0]
        )
        if vision_version is None:
            raise RuntimeError(
                f"Unsupported torch {torch_version}; run Install / Repair first."
            )
        if local:
            vision_version += "+" + local
        requirements = requirements.replace(
            "torchvision>=0.26.0", f"torchvision=={vision_version}"
        )
    constraints = []
    for package in ("torch", "torchaudio", "numpy", "scipy", "librosa", "transformers"):
        if package == "torchaudio" and not audio_matches:
            continue
        try:
            constraints.append(f"{package}=={metadata.version(package)}")
        except metadata.PackageNotFoundError:
            pass
    with tempfile.TemporaryDirectory(prefix="applio-uvr-") as directory:
        requirements_file = Path(directory) / "requirements.txt"
        constraints_file = Path(directory) / "constraints.txt"
        requirements_file.write_text(requirements, encoding="utf-8")
        constraints_file.write_text("\n".join(constraints), encoding="utf-8")
        command = [
            sys.executable,
            "-m",
            "pip",
            "install",
            "-r",
            str(requirements_file),
            "-c",
            str(constraints_file),
        ]
        if local and not rocm:
            command.extend(
                ["--extra-index-url", f"https://download.pytorch.org/whl/{local}"]
            )
        print("Installing optional audio separation dependencies…", flush=True)
        if rocm and (not vision or not audio_matches):
            target = marker.get("gfxTarget")
            if target:
                package = f"torchvision[device-{target}]"
            else:
                package = "torchvision"
                print(
                    "Warning: .rocm-installed has no gfxTarget; installing "
                    "torchvision without GPU kernels.",
                    file=sys.stderr,
                    flush=True,
                )
            # The ROCm index is the only source of the matching HIP build, and
            # --index-url keeps pip from preferring the CPU wheel on PyPI. It
            # goes first because onnx2torch requires torchvision.
            subprocess.run(
                [
                    sys.executable,
                    "-m",
                    "pip",
                    "install",
                    "-c",
                    str(constraints_file),
                    "--index-url",
                    marker.get("indexUrl") or ROCM_INDEX,
                    f"{package}==0.26.0+{local}",
                    f"torchaudio==2.11.0+{local}",
                ],
                check=True,
            )
        subprocess.run(command, check=True)
    importlib.invalidate_caches()
    if not all(importlib.util.find_spec(name) is not None for name in MODULES):
        raise RuntimeError("Audio separation dependencies are incomplete.")


if __name__ == "__main__":
    ensure_dependencies()
    print("UVR dependencies ready.", flush=True)
