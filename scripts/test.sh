#!/usr/bin/env bash
# Semua pemeriksaan yang wajib lulus sebelum perubahan konsensus diterima.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo clippy --workspace --all-targets --locked -- -D warnings
# Biner offline tidak boleh memuat kode jaringan.
if cargo tree -p uang-wallet --no-default-features -e normal --prefix none | grep -E '^uang-(network|node|rpc) '; then exit 1; fi
cargo clippy -p uang-wallet --no-default-features --locked -- -D warnings
cargo test --workspace --locked
python3 scripts/verify_vectors.py
if command -v cargo-audit >/dev/null; then cargo audit --deny warnings; else echo "Lewati: cargo-audit belum terpasang"; fi
