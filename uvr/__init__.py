"""Applio UVR — self-contained local stem separation (vocals, instrumentals, cleanup).

Vendored and distilled from the UVR / audio-separator ecosystem. No external
package imports from those libraries; only standard scientific Python
dependencies (torch, numpy, librosa, soundfile, scipy, tqdm, requests).

Heavy imports (torch and friends) stay inside ``uvr.separator`` so that
``uvr.models`` (catalog) and ``uvr.separate --list-models`` load instantly.
"""

import os

__version__ = "1.0.0"

OUTPUT_MODELS_DIRNAME = "rvc/models/uvr"
DEFAULT_OUTPUTS_DIRNAME = "assets/audios/uvr"


def uvr_models_dir(root_dir=None):
    """Resolve UVR model storage, honoring APPLIO_WEIGHTS_DIR with rvc/models/uvr fallback."""
    weights = os.environ.get("APPLIO_WEIGHTS_DIR", "").strip()
    if weights:
        base = (
            root_dir
            if root_dir is not None
            else (os.environ.get("APPLIO_ROOT") or os.getcwd())
        )
        weights_root = (
            weights if os.path.isabs(weights) else os.path.join(base, weights)
        )
        return os.path.join(weights_root, "uvr")
    base = root_dir if root_dir is not None else os.getcwd()
    return os.path.join(base, OUTPUT_MODELS_DIRNAME)


def uvr_outputs_dir(root_dir=None):
    """Resolve default UVR stem output directory, honoring APPLIO_OUTPUTS_DIR."""
    outputs = os.environ.get("APPLIO_OUTPUTS_DIR", "").strip()
    if outputs:
        base = (
            root_dir
            if root_dir is not None
            else (os.environ.get("APPLIO_ROOT") or os.getcwd())
        )
        outputs_root = (
            outputs if os.path.isabs(outputs) else os.path.join(base, outputs)
        )
        return os.path.join(outputs_root, "uvr")
    base = root_dir if root_dir is not None else os.getcwd()
    return os.path.join(base, DEFAULT_OUTPUTS_DIRNAME)


def __getattr__(name):
    if name == "separate_stems":
        from uvr.separator import separate_stems

        return separate_stems
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")


__all__ = [
    "DEFAULT_OUTPUTS_DIRNAME",
    "OUTPUT_MODELS_DIRNAME",
    "separate_stems",
    "uvr_models_dir",
    "uvr_outputs_dir",
]
