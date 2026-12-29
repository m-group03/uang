#!/usr/bin/env bash
# Pasang node devnet UANG di server Ubuntu 22.04/24.04 atau Debian 12, atau perbarui yang sudah ada.
# Aman dijalankan berulang kali. Panduan: docs/DEVNET.md
#
# Pengaturan lewat variabel lingkungan:
#   UANG_SEED=IP:17650   node pertama jaringan; kosongkan hanya di node pertama
#   UANG_PANTAU=1        kumpulkan ukuran seluruh jaringan dan tampilkan di /jaringan
#   UANG_TAMBANG=1       thread penambang; 0 = tidak menambang
#   UANG_ALAMAT=duang1.. penerima hadiah; kosong = kunci devnet dibuat di server ini
#   UANG_VERSI=main      cabang, tag, atau commit yang dipasang
set -euo pipefail
export HOME=/root PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

BASE=/opt/uang
CONF=/etc/uang.conf
# Versi yang dipakai saat pengujian.
RUST=1.100.1
gagal() { echo "GAGAL: $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || gagal "jalankan sebagai root"
command -v apt-get >/dev/null || gagal "hanya mendukung Ubuntu dan Debian"

# Pengaturan lama dipakai lagi saat memperbarui, kecuali yang diberikan sekarang.
SEED_BARU=${UANG_SEED-__} PANTAU_BARU=${UANG_PANTAU-__} TAMBANG_BARU=${UANG_TAMBANG-__} ALAMAT_BARU=${UANG_ALAMAT-__}
UANG_SEED= UANG_PANTAU=0 UANG_TAMBANG=1 UANG_ALAMAT=
# shellcheck disable=SC1090
[ ! -f "$CONF" ] || . "$CONF"
[ "$SEED_BARU" = __ ] || UANG_SEED=$SEED_BARU
[ "$PANTAU_BARU" = __ ] || UANG_PANTAU=$PANTAU_BARU
[ "$TAMBANG_BARU" = __ ] || UANG_TAMBANG=$TAMBANG_BARU
[ "$ALAMAT_BARU" = __ ] || UANG_ALAMAT=$ALAMAT_BARU
[[ $UANG_SEED =~ ^([A-Za-z0-9.-]+:[0-9]{1,5})?$ ]] || gagal "UANG_SEED harus IP:PORT"
[[ $UANG_PANTAU =~ ^[01]$ ]] || gagal "UANG_PANTAU harus 0 atau 1"
[[ $UANG_TAMBANG =~ ^[0-9]{1,3}$ ]] || gagal "UANG_TAMBANG harus angka"
[[ $UANG_ALAMAT =~ ^(duang1[a-z0-9]{50,90})?$ ]] || gagal "UANG_ALAMAT bukan alamat devnet"

echo "== Paket sistem"
export DEBIAN_FRONTEND=noninteractive
apt-get update -q
# chrony menjaga jam tetap tepat; waktu sebar blok dihitung dari jam server.
apt-get install -yq --no-install-recommends git curl ca-certificates build-essential chrony

# Kompilasi satu per satu memuncak sekitar 400 MB. Swap memberi cadangan di server kecil.
if [ "$(awk '/MemTotal|SwapTotal/{s+=$2} END{print int(s/1024)}' /proc/meminfo)" -lt 1800 ] && [ ! -f /swap-uang ]; then
  echo "== Swap 1 GB"
  if fallocate -l 1G /swap-uang && chmod 600 /swap-uang && mkswap -q /swap-uang && swapon /swap-uang; then
    echo '/swap-uang none swap sw 0 0' >>/etc/fstab
  else
    rm -f /swap-uang
    echo "Swap tidak bisa dibuat; kompilasi mungkin gagal bila memori kurang."
  fi
fi

echo "== Kode sumber dan kompilasi (beberapa menit, lebih lama di server kecil)"
mkdir -p "$BASE/bin"
export RUSTUP_HOME=$BASE/rustup CARGO_HOME=$BASE/cargo
if [ ! -x "$CARGO_HOME/bin/cargo" ]; then
  T=$(uname -m)-unknown-linux-gnu
  D=$(mktemp -d)
  curl --proto '=https' --tlsv1.2 -fsSL "https://static.rust-lang.org/rustup/dist/$T/rustup-init" -o "$D/rustup-init" ||
    gagal "Rust tidak tersedia untuk $T"
  curl --proto '=https' --tlsv1.2 -fsSL "https://static.rust-lang.org/rustup/dist/$T/rustup-init.sha256" -o "$D/sha256"
  [ "$(cut -c1-64 "$D/sha256")" = "$(sha256sum "$D/rustup-init" | cut -c1-64)" ] || gagal "checksum rustup tidak cocok"
  chmod +x "$D/rustup-init"
  "$D/rustup-init" -y -q --profile minimal --no-modify-path --default-toolchain "$RUST"
  rm -rf "$D"
fi
[ -d "$BASE/src/.git" ] || git clone -q https://github.com/m-group03/uang "$BASE/src"
git -C "$BASE/src" fetch -q --tags origin
VERSI=${UANG_VERSI:-main}
COMMIT=$(git -C "$BASE/src" rev-parse --verify -q "origin/$VERSI^{commit}" || git -C "$BASE/src" rev-parse --verify -q "$VERSI^{commit}") || gagal "versi $VERSI tidak ada"
git -C "$BASE/src" checkout -q --detach "$COMMIT"
JOBS=$(nproc)
[ "$(awk '/MemTotal/{print int($2/1024)}' /proc/meminfo)" -ge 3500 ] || JOBS=1
(cd "$BASE/src" && "$CARGO_HOME/bin/cargo" build --release --locked -j "$JOBS" -p uang-rpc -p uang-explorer -p uang-miner)

echo "== Pasang"
id uang >/dev/null 2>&1 || useradd --system --home-dir /var/lib/uang --shell /usr/sbin/nologin uang
install -d -o uang -g uang -m 750 /var/lib/uang
for b in uang-node uang-explorer uang-miner; do
  # Diganti lewat rename, sehingga proses yang sedang berjalan tidak terganggu.
  install -m 755 "$BASE/src/target/release/$b" "$BASE/bin/$b.baru"
  mv -f "$BASE/bin/$b.baru" "$BASE/bin/$b"
done
if [ -z "$UANG_ALAMAT" ] && [ "$UANG_TAMBANG" != 0 ]; then
  UANG_ALAMAT=$(setpriv --reuid uang --regid uang --clear-groups "$BASE/bin/uang-miner" keygen --out /var/lib/uang/kunci-devnet.seed | sed -n 's/^Alamat: //p')
  [ -n "$UANG_ALAMAT" ] || gagal "alamat penambang tidak bisa dibuat"
fi
SEED_ARG= PANTAU_ARG=
[ -z "$UANG_SEED" ] || SEED_ARG="--seed $UANG_SEED"
[ "$UANG_PANTAU" = 0 ] || PANTAU_ARG="--pantau otomatis"
cat >"$CONF" <<EOF
UANG_SEED="$UANG_SEED"
UANG_PANTAU="$UANG_PANTAU"
UANG_TAMBANG="$UANG_TAMBANG"
UANG_ALAMAT="$UANG_ALAMAT"
EOF

unit() { # nama, keterangan, setelah, perintah, tambahan
  cat >"/etc/systemd/system/$1.service" <<EOF
[Unit]
Description=$2
After=$3
Wants=$3
StartLimitIntervalSec=0

[Service]
User=uang
WorkingDirectory=/var/lib/uang
ExecStart=$BASE/bin/$4
Restart=always
RestartSec=10
TimeoutStopSec=60
$5
NoNewPrivileges=yes
ProtectSystem=strict
ReadWritePaths=/var/lib/uang
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
CapabilityBoundingSet=

[Install]
WantedBy=multi-user.target
EOF
}
unit uang-node "Full node UANG devnet" network-online.target "uang-node run --archive --data /var/lib/uang/node --listen 0.0.0.0:17650 $SEED_ARG" "LimitNOFILE=4096"
unit uang-explorer "Explorer UANG" uang-node.service "uang-explorer --node /var/lib/uang/node --listen 0.0.0.0:17660 $PANTAU_ARG" ""
unit uang-miner "Penambang UANG" uang-node.service "uang-miner mine --address $UANG_ALAMAT --node /var/lib/uang/node --threads $UANG_TAMBANG" "Nice=19"

if command -v ufw >/dev/null && ufw status | grep -q '^Status: active'; then
  ufw allow 17650/tcp
  ufw allow 17660/tcp
fi
systemctl daemon-reload
systemctl enable -q uang-node uang-explorer
systemctl restart uang-node uang-explorer
if [ "$UANG_TAMBANG" != 0 ]; then
  systemctl enable -q uang-miner
  systemctl restart uang-miner
else
  systemctl disable -q --now uang-miner || true
fi
echo "Selesai: UANG ${COMMIT:0:10}. Explorer di http://IP-SERVER:17660/"
[ "$UANG_PANTAU" = 0 ] || echo "Pantauan jaringan di http://IP-SERVER:17660/jaringan"
