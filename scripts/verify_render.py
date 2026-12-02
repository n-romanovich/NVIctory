#!/usr/bin/env python3
r"""Objective screenshot verification (Gate G5).

Checks:
1. Black/NaN-tile corruption (16x16 blocks with max channel == 0).
2. Magenta placeholder corruption (R > 220, G < 40, B > 220).
3. Shadow/dark-region luminance distribution (mean luma, p05/p50/p95).
4. Optional SSIM + PSNR comparison against a golden reference folder.
"""

import argparse
import glob
import json
import math
import os
import sys
from PIL import Image


def analyze_image(path: str) -> dict:
    im = Image.open(path).convert("RGB")
    w, h = im.size
    px = list(im.get_flattened_data())
    n = len(px)
    if n == 0:
        return {"path": path, "error": "empty"}

    lumas = []
    black_px = 0
    magenta_px = 0
    for r, g, b in px:
        y = 0.2126 * r + 0.7152 * g + 0.0722 * b
        lumas.append(y)
        if r == 0 and g == 0 and b == 0:
            black_px += 1
        if r > 220 and g < 40 and b > 220:
            magenta_px += 1

    # Check 16x16 all-zero tiles (NaN/unrendered blocks), both full-frame and
    # interior-only (excluding top/bottom 12% so 2.39:1 cinematic letterbox bars
    # do not trigger false positives).
    bw, bh = w // 16, h // 16
    zero_tiles = 0
    total_tiles = max(1, bw * bh)
    y_lo = max(0, int(round(bh * 0.12)))
    y_hi = min(bh, int(round(bh * 0.88)))
    interior_zero_tiles = 0
    interior_total_tiles = max(1, bw * max(1, y_hi - y_lo))
    for ty in range(bh):
        for tx in range(bw):
            all_zero = True
            for dy in range(16):
                row_off = (ty * 16 + dy) * w + tx * 16
                for dx in range(16):
                    r, g, b = px[row_off + dx]
                    if r > 1 or g > 1 or b > 1:
                        all_zero = False
                        break
                if not all_zero:
                    break
            if all_zero:
                zero_tiles += 1
                if y_lo <= ty < y_hi:
                    interior_zero_tiles += 1

    lumas_sorted = sorted(lumas)
    return {
        "path": path,
        "width": w,
        "height": h,
        "mean_luma": round(sum(lumas) / n, 2),
        "p05_luma": round(lumas_sorted[int(0.05 * (n - 1))], 2),
        "p50_luma": round(lumas_sorted[int(0.50 * (n - 1))], 2),
        "p95_luma": round(lumas_sorted[int(0.95 * (n - 1))], 2),
        "black_ratio": round(black_px / n, 4),
        "zero_tile_ratio": round(zero_tiles / total_tiles, 4),
        "interior_zero_tile_ratio": round(interior_zero_tiles / interior_total_tiles, 4),
        "magenta_ratio": round(magenta_px / n, 5),
    }


def compute_ssim_psnr(path_a: str, path_b: str, allow_resize: bool = False) -> dict:
    a = Image.open(path_a).convert("L")
    b = Image.open(path_b).convert("L")
    if a.size != b.size:
        if not allow_resize:
            return {
                "size_mismatch": True,
                "golden_size": list(a.size),
                "cand_size": list(b.size),
                "ssim": 0.0,
                "psnr_db": 0.0,
            }
        b = b.resize(a.size, Image.Resampling.BILINEAR)
    pa = list(a.get_flattened_data())
    pb = list(b.get_flattened_data())
    n = len(pa)
    mse = sum((x - y) ** 2 for x, y in zip(pa, pb)) / max(1, n)
    psnr = 99.0 if mse < 1e-9 else 10.0 * math.log10((255.0 ** 2) / mse)

    # Global + 8x8 tile-averaged SSIM (fast pure-Python)
    w, h = a.size
    c1 = (0.01 * 255.0) ** 2
    c2 = (0.03 * 255.0) ** 2
    ssim_vals = []
    step = 8
    for ty in range(0, h - step + 1, step):
        for tx in range(0, w - step + 1, step):
            vals_a = []
            vals_b = []
            for dy in range(step):
                off = (ty + dy) * w + tx
                vals_a.extend(pa[off:off + step])
                vals_b.extend(pb[off:off + step])
            m = len(vals_a)
            mu_a = sum(vals_a) / m
            mu_b = sum(vals_b) / m
            var_a = sum((x - mu_a) ** 2 for x in vals_a) / m
            var_b = sum((y - mu_b) ** 2 for y in vals_b) / m
            cov = sum((x - mu_a) * (y - mu_b) for x, y in zip(vals_a, vals_b)) / m
            num = (2.0 * mu_a * mu_b + c1) * (2.0 * cov + c2)
            den = (mu_a ** 2 + mu_b ** 2 + c1) * (var_a + var_b + c2)
            ssim_vals.append(num / den if den > 0 else 1.0)
    ssim = sum(ssim_vals) / max(1, len(ssim_vals))
    return {"ssim": round(ssim, 4), "psnr_db": round(psnr, 2)}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--cand", required=True, help="Candidate screenshot directory")
    ap.add_argument("--golden", default="", help="Optional golden screenshot directory")
    ap.add_argument("--min-ssim", type=float, default=0.985)
    ap.add_argument("--max-magenta", type=float, default=0.005)
    ap.add_argument("--max-black", type=float, default=0.90)
    ap.add_argument("--max-zero-tiles", type=float, default=0.05)
    ap.add_argument("--allow-resize", action="store_true", help="Allow resizing mismatched screenshot sizes")
    args = ap.parse_args()

    cand_files = sorted(glob.glob(os.path.join(args.cand, "*.png")))
    if not cand_files:
        print(json.dumps({"pass": False, "error": f"No PNGs in {args.cand}"}))
        return 1

    results = []
    passed = True
    for p in cand_files:
        info = analyze_image(p)
        if (
            info.get("magenta_ratio", 0.0) > args.max_magenta
            or info.get("black_ratio", 0.0) > args.max_black
            or info.get("interior_zero_tile_ratio", info.get("zero_tile_ratio", 0.0)) > args.max_zero_tiles
        ):
            info["corrupt"] = True
            passed = False
        else:
            info["corrupt"] = False
        if args.golden:
            gpath = os.path.join(args.golden, os.path.basename(p))
            if os.path.exists(gpath):
                cmp = compute_ssim_psnr(gpath, p, allow_resize=args.allow_resize)
                info.update(cmp)
                if cmp.get("size_mismatch") or cmp["ssim"] < args.min_ssim:
                    passed = False
        results.append(info)

    out = {"pass": passed, "images": results}
    print(json.dumps(out, indent=2))
    return 0 if passed else 2


if __name__ == "__main__":
    sys.exit(main())
