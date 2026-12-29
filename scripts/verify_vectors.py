#!/usr/bin/env python3
"""Implementasi kedua yang ditulis langsung dari docs/TECHNICAL_SPEC.md, hanya memakai
pustaka standar Python. Membandingkan hash genesis, UangHash v1, dan jadwal suplai dengan
tests/consensus/frozen.txt. Bila ini gagal, spesifikasi dan kode Rust tidak lagi sama."""
import hashlib, os, struct, sys

M = (1 << 64) - 1

def tagged(tag, data, n=32):
    t = tag.encode()
    return hashlib.shake_256(bytes([len(t)]) + t + data).digest(n)

def rol(x, n):
    return ((x << n) | (x >> (64 - n))) & M if n else x

def round_constants():
    r, out = 1, []
    for _ in range(24):
        rc = 0
        for j in range(7):
            if r & 1:
                rc |= 1 << ((1 << j) - 1)
            r = (r << 1) ^ (0x171 if r & 0x80 else 0)
        out.append(rc)
    return out

RC = round_constants()
# Pemetaan rho+pi: (indeks asal, indeks tujuan, rotasi)
RHO_PI = []
x, y = 1, 0
for t in range(24):
    RHO_PI.append((x + 5 * y, y + 5 * ((2 * x + 3 * y) % 5), (t + 1) * (t + 2) // 2 % 64))
    x, y = y, (2 * x + 3 * y) % 5

def keccak_p(a, rounds):
    for rc in RC[24 - rounds:]:
        c = [a[i] ^ a[i + 5] ^ a[i + 10] ^ a[i + 15] ^ a[i + 20] for i in range(5)]
        d = [c[(i + 4) % 5] ^ rol(c[(i + 1) % 5], 1) for i in range(5)]
        a = [a[i] ^ d[i % 5] for i in range(25)]
        b = [a[0]] + [0] * 24
        for s, t, r in RHO_PI:
            b[t] = rol(a[s], r)
        a = [b[i] ^ (~b[i - i % 5 + (i + 1) % 5] & M & b[i - i % 5 + (i + 2) % 5]) for i in range(25)]
        a[0] ^= rc
    return a

def self_test():
    # SHA3-256("") lewat permutasi di atas harus sama dengan hashlib.
    block = bytearray(200)
    block[0], block[135] = 6, 0x80
    out = keccak_p(list(struct.unpack("<25Q", block)), 24)
    assert struct.pack("<4Q", *out[:4]) == hashlib.sha3_256(b"").digest()

def uanghash(data, log2_rows, steps):
    s = list(struct.unpack("<25Q", tagged("UANG/pow-seed/v1", data, 200)))
    rows = 1 << log2_rows
    pad = []
    for _ in range(rows):
        s = keccak_p(s, 12)
        pad.append(s[:16])
    for _ in range(steps):
        a = s[24]
        for k in range(16):
            v = pad[a % rows][k]
            a = rol(((a ^ v) * (s[k] | 1)) & M, 29)
            s[k] ^= a
        s = keccak_p(s, 12)
        row = pad[s[16] % rows]
        for k in range(16):
            row[k] ^= s[k]
    return tagged("UANG/pow-final/v1", data + struct.pack("<25Q", *s))

def genesis(name, bits, nonce):
    extra = f"UANG {name} genesis 2026-12-29: fair launch, tanpa premine".encode()
    # versi | 0 input | 0 output | lock_height 0 | extra
    core = struct.pack("<HIIII", 1, 0, 0, 0, len(extra)) + extra
    leaf = lambda h: tagged("UANG/merkle-leaf/v1", h)
    tx_root = leaf(tagged("UANG/txid/v1", core))
    wit_root = leaf(tagged("UANG/wtxid/v1", core + struct.pack("<I", 0)))
    return struct.pack("<I", 1) + bytes(32) + tx_root + wit_root + struct.pack("<QIIQ", 1798502400, bits, 0, nonce)

def main():
    self_test()
    here = os.path.dirname(os.path.abspath(__file__))
    want = open(os.path.join(here, "../tests/consensus/frozen.txt")).read().split()
    dev = genesis("devnet", 0x2000FFFF, 27)
    assert len(dev) == 124
    got = [
        tagged("UANG/block/v1", dev).hex(),
        tagged("UANG/block/v1", genesis("regtest", 0x207FFFFF, 0)).hex(),
        uanghash(b"UANG", 14, 8192).hex(),
        uanghash(b"UANG", 6, 32).hex(),
    ]
    names = ["genesis devnet", "genesis regtest", "UangHash 2 MiB", "UangHash 8 KiB"]
    ok = True
    for n, g, w in zip(names, got, want):
        print(f"{'COCOK' if g == w else 'BEDA '}  {n}: {g}")
        ok &= g == w
    target = 0x00FFFF << (8 * (0x20 - 3))
    pow_ok = int.from_bytes(uanghash(dev, 14, 8192), "big") <= target
    print(f"{'COCOK' if pow_ok else 'BEDA '}  PoW genesis devnet memenuhi target")
    supply = sum(1_050_000 * (10**9 >> era) for era in range(64))
    print(f"Suplai akhir: {supply} sen = {supply / 1e8:.8f} UANG (<= 21.000.000: {supply <= 21 * 10**14})")
    sys.exit(0 if ok and pow_ok and supply <= 21 * 10**14 else 1)

main()
