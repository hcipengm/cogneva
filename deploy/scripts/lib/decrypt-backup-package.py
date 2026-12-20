#!/usr/bin/env python3
"""Stream a cogneva encrypted backup package's plaintext zstd archive to stdout.

Format (crates/cogneva/src/backup_crypto.rs):
  MAGIC (21 bytes) || salt (16 bytes) || frames
  frame := u32_le(length) || ChaCha20-Poly1305(key, nonce, aad=MAGIC, ciphertext)
  nonce := 4 zero bytes || u64_be(counter), counter starts at 0
  key := HKDF-SHA256(passphrase, salt, info=b"cogneva-backup-package-v1", len=32)
An empty plaintext frame (length == 16) is the authenticated terminator.
"""

import os
import struct
import sys

MAGIC = b"COGNEVA-BACKUP-ENC-1\n"
SALT_LEN = 16
TAG_LEN = 16
CHUNK = 1 << 20
MAX_FRAME = CHUNK + TAG_LEN
KEY_ENV = "COGNEVA_BACKUP_PACKAGE_KEY"


def fail(message: str) -> "NoReturn":
    print(f"decrypt-backup-package: {message}", file=sys.stderr)
    raise SystemExit(1)


def main() -> int:
    if len(sys.argv) != 2:
        fail("usage: decrypt-backup-package.py <package.tar.zst>")
    path = sys.argv[1]
    passphrase = os.environ.get(KEY_ENV)
    if not passphrase:
        fail(f"{KEY_ENV} is empty; the package is encrypted and needs its passphrase")

    try:
        from cryptography.hazmat.primitives import hashes
        from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
        from cryptography.hazmat.primitives.kdf.hkdf import HKDF
    except Exception as exc:  # pragma: no cover - environment dependent
        fail(f"python3-cryptography is required to decrypt a package: {exc}")

    try:
        stream = open(path, "rb")
    except OSError as exc:
        fail(f"cannot open {path}: {exc}")

    with stream:
        head = stream.read(len(MAGIC))
        if head != MAGIC:
            fail("not an encrypted cogneva backup package (magic mismatch)")
        salt = stream.read(SALT_LEN)
        if len(salt) != SALT_LEN:
            fail("truncated package: salt is incomplete")
        key = HKDF(
            algorithm=hashes.SHA256(),
            length=32,
            salt=salt,
            info=b"cogneva-backup-package-v1",
        ).derive(passphrase.encode("utf-8"))
        aead = ChaCha20Poly1305(key)
        out = sys.stdout.buffer
        counter = 0
        while True:
            raw_len = stream.read(4)
            if not raw_len:
                fail("encrypted package ended before its terminator frame")
            if len(raw_len) != 4:
                fail("encrypted package frame length prefix is incomplete")
            length = struct.unpack("<I", raw_len)[0]
            if length < TAG_LEN or length > MAX_FRAME:
                fail(f"encrypted package frame length {length} is out of range")
            frame = stream.read(length)
            if len(frame) != length:
                fail("encrypted package frame is truncated")
            nonce = b"\x00" * 4 + counter.to_bytes(8, "big")
            counter += 1
            try:
                plain = aead.decrypt(nonce, frame, MAGIC)
            except Exception:
                fail("decryption failed: wrong passphrase or a modified frame")
            if not plain:
                if stream.read(1):
                    fail("encrypted package has bytes after its terminator frame")
                break
            out.write(plain)
        out.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
