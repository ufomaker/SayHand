# SayHand Task State

- **Branch**: `android-port`
- **Status**: Phases 1–3 complete (`v1.0.38 / vc45`), now running Phase 4 (`mac-port` sync + full `cargo test` + release build + quantitative benchmarks).
- **Completed**:
  - Phase 1 (`f484393`, `v1.0.36 / vc43`): Android 14px ViT alignment, `src/progress.rs`, on-demand reflection & scroll-edge receipt, native `OpenApp` short-circuit.
  - Phase 2 (`1637805`, `v1.0.37 / vc44`): Block-hysteresis KV compaction (`8 -> 4`), ephemeral observation stripping, 5-gate micro-batch circuit breaker (`src/batch_guard.rs`) & `[NOT_EXECUTED]` tail receipts.
  - Phase 3 (`v1.0.38 / vc45`):
    - `src/voice_onset.rs` (4/4 unit tests pass), wired into `src/audio.rs`, `src/replay.rs`, `src/frame.rs`, `src/crops.rs`, `src/agent.rs`.
    - `src/caret.rs` (visual caret detector + `HeaderFingerprint` + one-shot `TextInputLicense` + `split_draft_and_send`), wired into `src/executor.rs`.
    - APK: `dist/SayHand-1.0.38-android-arm64-release.apk` (25M, SHA-256 `3f35a5dd5e1f88606fed9b10492794b92dec49121e5482e871fe588dc20f22f9`).
- **Next**:
  - Phase 4A: Sync shared Rust core onto `/tmp/sayhand-mac-sync` (`mac-port`), run full `cargo test --bin sayhand` & `cargo build --release --bin sayhand`.
  - Phase 4B: Run deterministic benchmark suite (`scripts/algo-bench-report.py --bench` + Rust `--nocapture` micro-bench), record exact measured numbers in `docs/ALGO_OPTIMIZATION_PLAN.md`, commit cleanly on both branches.
