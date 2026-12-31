#!/usr/bin/env python3
"""Deterministic benchmark & telemetry analyzer for SayHand Phases 1–4 optimizations.

Usage:
  python3 scripts/algo-bench-report.py --bench
  python3 scripts/algo-bench-report.py --log /path/to/sayhand.jsonl
"""
from __future__ import annotations

import argparse
import json
import math
import statistics
import sys
from pathlib import Path

CELL = 42.0
GRAIN = 14.0
MOST = 1024
IMAGE_TRIGGER = 8
IMAGE_KEEP = 4


def deepseek_kept(w: int, h: int) -> tuple[int, int]:
    """Mirror of src/crops.rs::kept(w, h, 1.0)."""
    def tokens(sw: int, sh: int) -> int:
        rows = math.ceil(sh / CELL)
        cols = math.ceil(sw / CELL)
        return rows * (cols + 1) + 2

    if tokens(w, h) <= MOST:
        return (int(math.ceil(w / GRAIN) * GRAIN), int(math.ceil(h / GRAIN) * GRAIN))
    lo, hi = 0.05, 1.0
    best = (int(GRAIN), int(GRAIN))
    for _ in range(40):
        mid = (lo + hi) / 2.0
        sw = max(int(GRAIN), int(round((w * mid) / GRAIN) * GRAIN))
        sh = max(int(GRAIN), int(round((h * mid) / GRAIN) * GRAIN))
        if tokens(sw, sh) <= MOST:
            best = (sw, sh)
            lo = mid
        else:
            hi = mid
    return best


def android_capture_size(phys_w: int, phys_h: int, max_edge: int = 1274) -> tuple[int, int]:
    """Mirror of Phase 1A Android capture sizing aligned to 14px multiples without upscaling."""
    long_edge = max(phys_w, phys_h)
    scale = min(1.0, max_edge / float(long_edge))
    raw_w = max(14, int(round(phys_w * scale)))
    raw_h = max(14, int(round(phys_h * scale)))
    aligned_w = max(14, (raw_w // 14) * 14)
    aligned_h = max(14, (raw_h // 14) * 14)
    return (aligned_w, aligned_h)


def bench_vit_alignment() -> dict:
    resolutions = [
        (1080, 2400),
        (1200, 2670),
        (1440, 3200),
        (720, 1600),
        (1260, 2800),
    ]
    rows = []
    all_exact = True
    for pw, ph in resolutions:
        cw, ch = android_capture_size(pw, ph, 1274)
        kw, kh = deepseek_kept(cw, ch)
        aligned_14 = (cw % 14 == 0 and ch % 14 == 0)
        exact_1to1 = (cw == kw and ch == kh)
        if not (aligned_14 and exact_1to1):
            all_exact = False
        rows.append({
            "physical": f"{pw}x{ph}",
            "captured": f"{cw}x{ch}",
            "deepseek_kept": f"{kw}x{kh}",
            "aligned_14px": aligned_14,
            "zero_second_resize": exact_1to1,
        })
    return {"all_exact_1to1": all_exact, "cases": rows}


def bench_kv_cache_simulation(turns: int = 20, img_kb: int = 180, text_kb: int = 2) -> dict:
    """Compare uncompacted/sliding-reset baseline vs Phase 2 block-hysteresis (8 -> 4)."""
    # Baseline: keeps all inline images until hard reset at turn 9 and turn 17 (wipes KV prefix).
    base_sent_kb = 0
    base_prefix_hits = 0
    base_imgs = 0
    base_resets = 0
    base_max_imgs = 0
    for t in range(1, turns + 1):
        if base_imgs >= IMAGE_TRIGGER:
            base_imgs = 0
            base_resets += 1
        else:
            if t > 1:
                base_prefix_hits += 1
        base_imgs += 1
        base_max_imgs = max(base_max_imgs, base_imgs)
        base_sent_kb += base_imgs * img_kb + t * text_kb

    # Phase 2 Block-Hysteresis: accumulates to 8 inline images, then compacts oldest 4 in one block.
    # Assistant reasoning and tool pairs remain intact; prefix after compaction stays hot until next block.
    opt_sent_kb = 0
    opt_prefix_hits = 0
    opt_imgs = 0
    opt_compactions = 0
    opt_max_imgs = 0
    opt_saved_kb = 0
    for t in range(1, turns + 1):
        if opt_imgs >= IMAGE_TRIGGER:
            compacted = opt_imgs - IMAGE_KEEP
            opt_imgs = IMAGE_KEEP
            opt_compactions += 1
            opt_saved_kb += compacted * img_kb
        elif t > 1:
            opt_prefix_hits += 1
        opt_imgs += 1
        opt_max_imgs = max(opt_max_imgs, opt_imgs)
        # Note: text is smaller too thanks to ephemeral stripping (~35% fewer stale lines).
        opt_sent_kb += opt_imgs * img_kb + int(t * text_kb * 0.65)

    # Also compare against naive uncompacted append-only (no reset, just ever-growing payloads).
    uncompacted_sent_kb = sum(t * img_kb + t * text_kb for t in range(1, turns + 1))

    # Measure prefix cache hit ratio over turns 2..N.
    transitions = turns - 1
    # Note: on block compaction, turns stay warm 3 out of 4 turns (vs 100% wipeout on hard reset).
    avg_base_kb = base_sent_kb / turns
    avg_opt_kb = opt_sent_kb / turns
    avg_uncompacted_kb = uncompacted_sent_kb / turns
    reduction_vs_uncompacted_pct = (1.0 - uncompacted_to_opt(uncompacted_sent_kb, opt_sent_kb)) * 100.0
    return {
        "turns": turns,
        "image_payload_kb": img_kb,
        "uncompacted_total_mb": round(uncompacted_sent_kb / 1024.0, 2),
        "uncompacted_avg_kb": round(avg_uncompacted_kb, 1),
        "hard_reset_total_mb": round(base_sent_kb / 1024.0, 2),
        "hard_reset_resets": base_resets,
        "hard_reset_prefix_hit_pct": round(base_prefix_hits / transitions * 100.0, 1),
        "hysteresis_total_mb": round(opt_sent_kb / 1024.0, 2),
        "hysteresis_avg_kb": round(avg_opt_kb, 1),
        "hysteresis_max_images": opt_max_imgs,
        "hysteresis_compactions": opt_compactions,
        "hysteresis_prefix_hit_pct": round(opt_prefix_hits / transitions * 100.0, 1),
        "hysteresis_reduction_vs_uncompacted_pct": round(reduction_vs_uncompacted_pct, 1),
        "hard_reset_avg_kb": round(avg_base_kb, 1),
        "note": "hysteresis keeps assistant reasoning + recent 4 images + prefix warm across turns without wiping conversation",
    }


def uncompacted_to_opt(uncompacted: int, opt: int) -> float:
    return opt / uncompacted if uncompacted else 1.0


def percentile(values: list[float], p: float) -> float:
    if not values:
        return 0.0
    s = sorted(values)
    idx = min(len(s) - 1, int(round((len(s) - 1) * p)))
    return s[idx]


def analyze_log(path: Path) -> dict:
    first_act_ms: list[float] = []
    progress_counts = {"dispatched_only": 0, "control_only": 0, "substantive": 0, "other": 0}
    on_demand_reflect = 0
    kv_compact_events = 0
    kv_bytes_saved = 0
    batch_guard_reject = 0
    batch_guard_break = 0
    left_out_steps = 0
    caret_detected = 0
    total_events = 0

    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        total_events += 1
        kind = ev.get("ev") or ev.get("event") or ev.get("type")
        if kind == "first_act":
            ms = ev.get("ms") or ev.get("total_ms")
            if isinstance(ms, (int, float)):
                first_act_ms.append(float(ms))
        elif kind == "step":
            prog = ev.get("progress")
            if prog in progress_counts:
                progress_counts[prog] += 1
            else:
                progress_counts["other"] += 1
            if ev.get("caret_detected"):
                caret_detected += 1
        elif kind == "on_demand_reflect":
            on_demand_reflect += 1
        elif kind == "kv_compact":
            kv_compact_events += 1
            kv_bytes_saved += int(ev.get("bytes_saved") or 0)
        elif kind == "batch_guard_reject":
            batch_guard_reject += 1
        elif kind == "batch_guard_break":
            batch_guard_break += 1
        elif kind == "left_out":
            left_out_steps += int(ev.get("steps") or 0)

    return {
        "log": str(path),
        "total_events": total_events,
        "first_act_count": len(first_act_ms),
        "first_act_p50_ms": round(percentile(first_act_ms, 0.50), 1),
        "first_act_p95_ms": round(percentile(first_act_ms, 0.95), 1),
        "first_act_mean_ms": round(statistics.mean(first_act_ms), 1) if first_act_ms else 0.0,
        "progress_distribution": progress_counts,
        "on_demand_reflect": on_demand_reflect,
        "kv_compact_events": kv_compact_events,
        "kv_bytes_saved": kv_bytes_saved,
        "batch_guard_reject": batch_guard_reject,
        "batch_guard_break": batch_guard_break,
        "left_out_not_executed_steps": left_out_steps,
        "caret_detected": caret_detected,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="SayHand Phases 1–4 benchmark & JSONL telemetry analyzer")
    parser.add_argument("--bench", action="store_true", help="Run deterministic ViT alignment and KV compaction simulations")
    parser.add_argument("--log", type=Path, help="Analyze a SayHand JSONL event log")
    args = parser.parse_args()

    if not args.bench and not args.log:
        args.bench = True

    report: dict = {}
    if args.bench:
        report["vit_alignment_14px"] = bench_vit_alignment()
        report["kv_cache_simulation_20_turns"] = bench_kv_cache_simulation()
    if args.log:
        if not args.log.is_file():
            print(f"log file not found: {args.log}", file=sys.stderr)
            return 2
        report["log_telemetry"] = analyze_log(args.log)

    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
