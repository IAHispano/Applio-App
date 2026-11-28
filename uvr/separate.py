"""Applio UVR separation entry point (engine utility, no UI dependencies).

Prints progress to stderr and a single JSON document to stdout with the
relative stem paths, following the backend job convention.
"""

import json
import logging
import os
import sys

code_root = os.environ.get("APPLIO_CODE_ROOT", "").strip()
if code_root:
    if sys.path[:1] != [code_root]:
        if code_root in sys.path:
            sys.path.remove(code_root)
        sys.path.insert(0, code_root)
else:
    now_dir = os.getcwd()
    if now_dir not in sys.path:
        sys.path.insert(0, now_dir)

from uvr import OUTPUT_MODELS_DIRNAME, models as catalog, uvr_models_dir, uvr_outputs_dir


def _engine():
    from uvr.separator import separate_stems

    return OUTPUT_MODELS_DIRNAME, separate_stems


def _rel_or_abs(path, start):
    try:
        return os.path.relpath(path, start).replace("\\", "/")
    except ValueError:
        return os.path.abspath(path).replace("\\", "/")


logging.basicConfig(level=logging.INFO, format="[uvr] %(message)s")


def main():
    import argparse

    parser = argparse.ArgumentParser(description="Applio UVR stem separator")
    parser.add_argument("--input-path", default=None, help="Input audio file")
    parser.add_argument(
        "--model", default=None, help="UVR model key or weight filename"
    )
    parser.add_argument(
        "--output-dir",
        default=None,
        help="Directory for stems (defaults to outputs dir)",
    )
    parser.add_argument(
        "--output-format",
        default="wav",
        choices=["wav", "flac", "mp3"],
        help="Stem file format",
    )
    parser.add_argument(
        "--device", default="auto", help="Compute device: 'auto', 'cpu' or a CUDA index"
    )
    parser.add_argument(
        "--single-stem", default="all", help="Write only this stem, or 'all'"
    )
    parser.add_argument(
        "--vr-aggression", type=int, default=None, help="VR extraction intensity 1-100"
    )
    parser.add_argument("--vr-window", type=int, default=None, help="VR window size")
    parser.add_argument("--vr-batch", type=int, default=None, help="VR batch size")
    parser.add_argument(
        "--vr-tta",
        action="store_true",
        help="VR test-time augmentation (slow, cleaner)",
    )
    parser.add_argument(
        "--vr-high-end",
        action="store_true",
        help="VR high-end frequency mirroring process",
    )
    parser.add_argument(
        "--vr-post-process",
        action="store_true",
        help="VR post-process: mute low-volume vocals left in the stem",
    )
    parser.add_argument(
        "--vr-post-threshold",
        type=float,
        default=None,
        help="VR post-process threshold (lower removes more residues)",
    )
    parser.add_argument(
        "--mdx-segment", type=int, default=None, help="MDX segment size"
    )
    parser.add_argument(
        "--mdx-overlap", type=float, default=None, help="MDX window overlap 0-0.99"
    )
    parser.add_argument("--mdx-batch", type=int, default=None, help="MDX batch size")
    parser.add_argument(
        "--mdx-hop", type=int, default=None, help="MDX hop length (stride)"
    )
    parser.add_argument(
        "--mdx-denoise",
        action="store_true",
        help="MDX denoising pass during separation",
    )
    parser.add_argument(
        "--mdxc-segment", type=int, default=None, help="MDXC segment size"
    )
    parser.add_argument(
        "--mdxc-override-segment",
        action="store_true",
        help="Override the model's default MDXC segment size",
    )
    parser.add_argument(
        "--mdxc-overlap",
        type=int,
        default=None,
        help="MDXC overlapping prediction windows (>= 1)",
    )
    parser.add_argument("--mdxc-batch", type=int, default=None, help="MDXC batch size")
    parser.add_argument(
        "--mdxc-pitch-shift",
        type=int,
        default=0,
        help="Shift audio pitch by a number of semitones while processing",
    )
    parser.add_argument(
        "--roformer-chunk",
        type=float,
        default=None,
        help="Roformer chunk length in seconds (model config default)",
    )
    parser.add_argument(
        "--roformer-overlap",
        type=int,
        default=None,
        help="Roformer overlapping prediction windows (>= 1)",
    )
    parser.add_argument(
        "--roformer-batch", type=int, default=None, help="Roformer batch size"
    )
    parser.add_argument(
        "--roformer-denoise",
        action="store_true",
        help="Dual-pass Roformer denoise (reduces noise, doubles inference)",
    )
    parser.add_argument(
        "--demucs-segment",
        default=None,
        help="Demucs segment seconds, or 'Default' for the optimal size",
    )
    parser.add_argument(
        "--demucs-shifts", type=int, default=None, help="Demucs prediction shifts"
    )
    parser.add_argument(
        "--demucs-overlap",
        type=float,
        default=None,
        help="Demucs window overlap 0-0.99",
    )
    parser.add_argument(
        "--demucs-no-split",
        action="store_true",
        help="Disable Demucs chunk splitting (slower, more VRAM)",
    )
    parser.add_argument(
        "--list-models",
        action="store_true",
        help="Print the model catalog as JSON and exit",
    )
    parser.add_argument(
        "--list-variants",
        action="store_true",
        help="Print the available roformer variant keys as JSON and exit",
    )
    parser.add_argument(
        "--fetch-only",
        default=None,
        metavar="KEY",
        help="Ensure a catalog entry's files are present (download if needed), "
        "print the resolved model as JSON and exit",
    )
    args = parser.parse_args()

    if args.list_models:
        repo_root = os.getcwd()
        models = [m.to_dict(repo_root) for m in catalog.MODELS]
        models.sort(key=lambda m: not m.get("downloaded", False))
        print("APPLIO_JSON:" + json.dumps({"models": models}))
        return

    if args.list_variants:
        from uvr.roformer_lib.registry import OFFICIAL_VARIANTS, available_variants

        variants = available_variants()
        print(
            "APPLIO_JSON:"
            + json.dumps(
                {
                    "variants": variants,
                    "official": sorted(set(variants) & OFFICIAL_VARIANTS),
                }
            )
        )
        return

    if args.fetch_only:
        from uvr.separator import fetch_model

        try:
            info = fetch_model(args.fetch_only)
        except ValueError as error:
            print(f"UVR model import failed: {error}", file=sys.stderr)
            raise SystemExit(1)
        print("APPLIO_JSON:" + json.dumps(info))
        return

    if not args.input_path or not args.model:
        parser.error(
            "--input-path and --model are required unless --list-models is used"
        )

    repo_root = os.getcwd()
    output_dir = args.output_dir or uvr_outputs_dir(repo_root)
    os.makedirs(output_dir, exist_ok=True)

    resolved = catalog.resolve(args.model)
    if resolved is None:
        parser.error(f"Unknown UVR model '{args.model}'")
    if resolved.arch == "vr":
        overrides = {
            "aggression": args.vr_aggression,
            "window_size": args.vr_window,
            "batch_size": args.vr_batch,
            "enable_tta": True if args.vr_tta else None,
            "high_end_process": True if args.vr_high_end else None,
            "enable_post_process": True if args.vr_post_process else None,
            "post_process_threshold": args.vr_post_threshold,
        }
    elif resolved.arch == "mdx":
        overrides = {
            "segment_size": args.mdx_segment,
            "overlap": args.mdx_overlap,
            "batch_size": args.mdx_batch,
            "hop_length": args.mdx_hop,
            "enable_denoise": True if args.mdx_denoise else None,
        }
    elif resolved.arch == "mdxc":
        if args.mdxc_overlap is not None and args.mdxc_overlap < 1:
            parser.error("--mdxc-overlap must be >= 1")
        overrides = {
            "segment_size": args.mdxc_segment,
            "override_model_segment_size": (
                True if args.mdxc_override_segment else None
            ),
            "overlap": args.mdxc_overlap,
            "batch_size": args.mdxc_batch,
            "pitch_shift": args.mdxc_pitch_shift,
        }
    elif resolved.arch == "demucs":
        demucs_segment = args.demucs_segment
        if demucs_segment is not None and demucs_segment != "Default":
            try:
                demucs_segment = int(demucs_segment)
            except (TypeError, ValueError):
                parser.error("--demucs-segment must be 'Default' or seconds")
            if demucs_segment < 1:
                parser.error("--demucs-segment must be >= 1 second")
        else:
            demucs_segment = None
        overrides = {
            "segment_size": demucs_segment,
            "shifts": args.demucs_shifts,
            "overlap": args.demucs_overlap,
            "segments_enabled": False if args.demucs_no_split else None,
        }
    elif resolved.arch == "roformer":
        if args.roformer_chunk is not None and args.roformer_chunk < 1:
            parser.error("--roformer-chunk must be >= 1 second")
        if args.roformer_overlap is not None and args.roformer_overlap < 1:
            parser.error("--roformer-overlap must be >= 1")
        overrides = {
            "chunk_seconds": args.roformer_chunk,
            "overlap": args.roformer_overlap,
            "batch_size": args.roformer_batch,
            "enable_denoise": True if args.roformer_denoise else None,
        }
    else:
        overrides = {}
    device = (args.device or "auto").lower()
    device_index = None
    if device == "cpu":
        use_gpu = False
    elif device == "auto":
        use_gpu = True
    elif device.isdigit():
        device_index = int(device)
        use_gpu = True
    else:
        parser.error("--device must be 'auto', 'cpu' or a CUDA index")
    _, separate_stems = _engine()
    primary_dir = os.path.join(uvr_models_dir(repo_root), resolved.key)
    legacy_dir = os.path.join(repo_root, OUTPUT_MODELS_DIRNAME, resolved.key)
    if (
        primary_dir != legacy_dir
        and not all(
            os.path.isfile(os.path.join(primary_dir, fn))
            and os.path.getsize(os.path.join(primary_dir, fn)) > 0
            for fn, _ in resolved.files
        )
        and all(
            os.path.isfile(os.path.join(legacy_dir, fn))
            and os.path.getsize(os.path.join(legacy_dir, fn)) > 0
            for fn, _ in resolved.files
        )
    ):
        models_dir = legacy_dir
    else:
        models_dir = primary_dir
    stems = separate_stems(
        input_path=args.input_path,
        model_key=args.model,
        models_dir=models_dir,
        output_dir=output_dir,
        output_format=args.output_format,
        use_gpu=use_gpu,
        single_stem=args.single_stem,
        arch_overrides=overrides,
        logger=logging.getLogger("uvr"),
        device_index=device_index,
    )
    if not stems:
        logging.getLogger("uvr").error(
            "Separation produced no output files — see errors above."
        )
        sys.exit(1)
    rel = {name: _rel_or_abs(path, repo_root) for name, path in stems.items()}
    lowered = {name.lower(): path for name, path in rel.items()}
    want = (resolved.target or "").lower()
    primary = lowered.get(want, next(iter(rel.values()), None))
    print("APPLIO_JSON:" + json.dumps({"stems": rel, "outputFile": primary}))


if __name__ == "__main__":
    main()
