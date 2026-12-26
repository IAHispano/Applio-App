"""Bound the lifetime of Windows CUDA embedding workers on large datasets."""

import ast
import os
from functools import partial
from pathlib import Path

# Leave headroom below the earliest reported stall (~660 clips per GPU).
FILES_PER_GPU = 256


def run_embeddings(run, files, devices, *args):
    # Each upstream call owns and joins a fresh process pool.
    if not all(device.startswith("cuda:") for device in devices):
        return run(files, devices, *args)

    # Avoid starting CUDA processes just to skip previously saved embeddings.
    pending = [file for file in files if not os.path.exists(file[3])]
    batch_size = FILES_PER_GPU * len(devices)
    for start in range(0, len(pending), batch_size):
        batch = pending[start : start + batch_size]
        print(f"Embedding extraction: {start + 1}-{start + len(batch)}/{len(pending)}")
        run(batch, devices[: len(batch)], *args)


def main():
    from backend.train.extract import extract

    # The pinned CLI has no main() function. Reuse its entry point so pitch,
    # metadata and file list generation still run exactly once. Keep workers
    # in their importable module for multiprocessing's Windows spawn mode.
    script = Path(extract.__file__)
    tree = ast.parse(script.read_text(encoding="utf-8"), filename=str(script))
    entry = tree.body[-1]
    if (
        not isinstance(entry, ast.If)
        or ast.unparse(entry.test) != "__name__ == '__main__'"
    ):
        raise RuntimeError("Extraction entry point changed; update the desktop adapter")
    tree.body = entry.body
    extract.run_embedding_extraction = partial(
        run_embeddings, extract.run_embedding_extraction
    )
    exec(compile(tree, str(script), "exec"), vars(extract))


if __name__ == "__main__":
    main()
