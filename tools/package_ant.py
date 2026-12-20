#!/usr/bin/env python3
"""Build the source-only Ant integration kit from a committed tree."""
import argparse
import hashlib
import re
import subprocess
import zipfile
from pathlib import Path

ALLOWED = (
    "LICENSE", "THIRD_PARTY.md", "docs/PROTOCOL.md",
    "addons/authoritative_link/client.gd",
    "addons/authoritative_link/internal/wire.gd",
    "rust/Cargo.toml", "rust/Cargo.lock", "rust/src/lib.rs",
    "rust/src/local_tls.rs", "rust/src/session.rs", "rust/src/wire.rs",
    "rust/src/push/mod.rs", "rust/src/push/queue.rs",
    "examples/rust-echo/Cargo.toml", "examples/rust-echo/Cargo.lock",
    "examples/rust-echo/src/main.rs", "examples/godot-smoke/ant_smoke.gd",
)
VERSION = "0.1.0"

def blob(ref, name):
    return subprocess.check_output(["git", "show", f"{ref}:{name}"])

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--ref", default="HEAD")
    p.add_argument("--output", type=Path, default=Path("dist"))
    args=p.parse_args()
    ref=subprocess.check_output(["git", "rev-parse", "--verify", args.ref+"^{commit}"],text=True).strip()
    assert re.fullmatch(r"[a-f0-9]{40}",ref)
    files={name:blob(ref,name) for name in ALLOWED}
    # The kit ships the independent example below, not the repository test example.
    cargo=files["rust/Cargo.toml"]
    stanza=(b'[[example]]\nname = "echo"\npath = "examples/echo.rs"\n'
            b'required-features = ["local-tls"]\n\n')
    assert cargo.count(stanza)==1
    files["rust/Cargo.toml"]=cargo.replace(stanza,b"")
    files["docs/PROTOCOL.md"]=files["docs/PROTOCOL.md"].replace(
        b"(INTEGRATION.md)",b"(../README.md)")
    assert b"(INTEGRATION.md)" not in files["docs/PROTOCOL.md"]
    files["README.md"]=blob(ref,"docs/PACKAGE.md").replace(
        b"(../LICENSE)",b"(LICENSE)").replace(b"(./PROTOCOL.md)",b"(docs/PROTOCOL.md)")
    files["SOURCE.txt"]=f"Ant {VERSION}\nGit commit: {ref}\nWire protocol: 1\n".encode()
    if any(re.search(rb'PRIVATE KEY-----|[A-Z]:[\\/](?:Users|godotprojects)|/workspace/',data,re.I)
           for data in files.values()):
        raise ValueError("Unexpected machine path or private key in source kit")
    dest=args.output
    dest.mkdir(parents=True,exist_ok=True)
    z=dest/f"Ant-{VERSION}.zip"
    sums=dest/"SHA256SUMS.txt"
    if z.exists() or sums.exists(): raise FileExistsError("Use a fresh output directory")
    with zipfile.ZipFile(z,"x",zipfile.ZIP_DEFLATED,compresslevel=9) as out:
        for name,data in sorted(files.items()):
            entry=zipfile.ZipInfo(name,(2020,1,1,0,0,0))
            entry.create_system=3
            entry.external_attr=0o100644<<16
            out.writestr(entry,data,zipfile.ZIP_DEFLATED,compresslevel=9)
    with zipfile.ZipFile(z) as out:
        assert out.testzip() is None and sorted(out.namelist())==sorted(files)
        assert all(out.read(name)==data for name,data in files.items())
    digest=hashlib.sha256(z.read_bytes()).hexdigest()
    sums.write_bytes(f"{digest}  {z.name}\n".encode())
    print(f"PACKAGE  {ref}  {len(files)} files  {z.stat().st_size} bytes  sha256={digest}")

if __name__=="__main__":
    main()
