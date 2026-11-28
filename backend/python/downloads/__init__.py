"""App-owned downloads helpers."""

import os
from pathlib import Path


def resolve_weights_dir(root=None) -> Path:
    """Resolve shared engine weights from APPLIO_WEIGHTS_DIR with rvc/models fallback."""
    override = os.environ.get("APPLIO_WEIGHTS_DIR", "").strip()
    base = Path(root or os.environ.get("APPLIO_ROOT") or Path.cwd())
    if override:
        path = Path(override)
        return path if path.is_absolute() else base / path
    return base / "rvc" / "models"
