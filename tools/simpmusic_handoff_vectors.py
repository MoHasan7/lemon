#!/usr/bin/env python3
"""Reference implementation of SMLH1 (SimpMusic <- Lemon sign-in handoff) and test-vector generator.
Both apps check these vectors in CI: SimpMusic (Kotlin, fix/ci/LemonHandoffCheck.kt) and Lemon (Rust, src/simpsign.rs tests)."""
import base64, hashlib, hmac, json, sys
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF
from cryptography.hazmat.primitives import hashes

ALPH = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"
SALT = b"SMLH1 SimpMusic<-Lemon handoff"

def b32(b):
    bits = int.from_bytes(b, "big"); n = len(b) * 8
    return "".join(ALPH[(bits >> (n - 5 * (i + 1))) & 31] for i in range(n // 5))

def show(code):
    return "-".join(code[i:i+4] for i in range(0, len(code), 4))

def b64u(b): return base64.urlsafe_b64encode(b).rstrip(b"=").decode()

def keys(code_bytes, port):
    okm = HKDF(algorithm=hashes.SHA256(), length=64, salt=SALT, info=f"SMLH1 keys|127.0.0.1:{port}".encode()).derive(code_bytes)
    return okm[:32], okm[32:]

def mac(k, label, n): return b64u(hmac.new(k, f"SMLH1 {label}|{n}".encode(), hashlib.sha256).digest())

def main():
    code_bytes = bytes(range(1, 21))          # fixed for the vector; the apps use 20 random bytes
    port = 52345
    code = b32(code_bytes)
    aes, mk = keys(code_bytes, port)
    hello_n = b64u(bytes(range(100, 116)))
    nonce = bytes(range(200, 212))
    pt = json.dumps({"v": 1, "from": "Lemon", "ts": 1798675200, "cookies": [
        {"name": "SAPISID", "value": "abc/def", "domain": ".youtube.com", "path": "/", "secure": True, "httpOnly": False, "expires": 1830211200},
        {"name": "SID", "value": "g.a000-xyz", "domain": ".google.com", "path": "/", "secure": False, "httpOnly": True, "expires": -1}]},
        separators=(",", ":"), ensure_ascii=False)
    aad = f"SMLH1 handoff|127.0.0.1:{port}"
    ct = AESGCM(aes).encrypt(nonce, pt.encode(), aad.encode())
    other_aes, _ = keys(code_bytes, port + 1)
    v = {
        "protocol": "SMLH1",
        "code_bytes_hex": code_bytes.hex(),
        "code": code,
        "code_display": show(code),
        "pairing": f"SMLH1:{port}:{show(code)}",
        "port": port,
        "aes_key_hex": aes.hex(),
        "mac_key_hex": mk.hex(),
        "other_port_aes_key_hex": other_aes.hex(),
        "hello_n": hello_n,
        "hello_proof": mac(mk, "hello", hello_n),
        "nonce": b64u(nonce),
        "aad": aad,
        "plaintext": pt,
        "ct": b64u(ct),
        "ack": mac(mk, "ack", b64u(nonce)),
        "tampered_ct": b64u(ct[:-1] + bytes([ct[-1] ^ 1])),
    }
    json.dump(v, sys.stdout, indent=2, ensure_ascii=False); print()

if __name__ == "__main__":
    main()
