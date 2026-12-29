#!/usr/bin/env bash
# Semua pemeriksaan yang wajib lulus sebelum perubahan konsensus diterima.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python3 scripts/verify_vectors.py
if command -v cargo-audit >/dev/null; then cargo audit --deny warnings; else echo "Lewati: cargo-audit belum terpasang"; fi
