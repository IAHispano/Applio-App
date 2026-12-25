"""Unify Applio-App's `backend.python` adapters with the pinned Applio `backend.*` package."""

import os
from pathlib import Path
from pkgutil import extend_path

__path__ = extend_path(__path__, __name__)

_engine_backend = (
    Path(
        os.environ.get("APPLIO_BACKEND_ROOT")
        or Path(__file__).resolve().parent / "applio"
    )
    / "backend"
)
if _engine_backend.is_dir():
    _engine_backend_str = str(_engine_backend)
    if _engine_backend_str not in __path__:
        __path__.append(_engine_backend_str)
