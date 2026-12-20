#!/usr/bin/env python3
"""Install the built kit into independent empty Godot and Rust hosts."""
import argparse
import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tempfile
import time
import zipfile

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("zip",type=Path)
    p.add_argument("--godot",required=True)
    p.add_argument("--commit",required=True)
    a=p.parse_args()
    archive=a.zip.resolve()
    digest=hashlib.sha256(archive.read_bytes()).hexdigest()
    assert (archive.parent/"SHA256SUMS.txt").read_text()==f"{digest}  {archive.name}\n"
    godot=shutil.which(a.godot) or str(Path(a.godot).resolve())
    with tempfile.TemporaryDirectory(prefix="Ant independent ") as cwd:
        tmp=Path(cwd)
        kit=tmp/"Source kit"
        with zipfile.ZipFile(archive) as z:
            assert z.testzip() is None
            for name in z.namelist():
                member=PurePosixPath(name)
                assert not member.is_absolute() and ".." not in member.parts and "\\" not in name
            assert f"Git commit: {a.commit}\n" in z.read("SOURCE.txt").decode()
            z.extractall(kit)
        rust=tmp/"Independent Rust host"
        shutil.copytree(kit/"examples/rust-echo",rust)
        manifest=rust/"Cargo.toml"
        text=manifest.read_text()
        assert text.count("../../rust")==1
        manifest.write_text(text.replace("../../rust","../Source kit/rust"))
        game=tmp/"Empty Godot project"
        game.mkdir()
        (game/"project.godot").write_text("config_version=5\n[application]\nconfig/name=\"Ant release verification\"\n")
        shutil.copytree(kit/"addons/authoritative_link",game/"addons/authoritative_link")
        shutil.copyfile(kit/"examples/godot-smoke/ant_smoke.gd",game/"ant_smoke.gd")
        env=dict(os.environ,CARGO_TARGET_DIR=str(tmp/"target"),
                 XDG_CACHE_HOME=str(tmp/"godot-cache"),XDG_CONFIG_HOME=str(tmp/"godot-config"),
                 XDG_DATA_HOME=str(tmp/"godot-data"))
        subprocess.run(["cargo","build","--locked"],cwd=rust,env=env,check=True,timeout=240)
        assert (rust/"Cargo.lock").read_bytes()==(kit/"examples/rust-echo/Cargo.lock").read_bytes()
        binary=tmp/"target/debug/ant-echo-host"
        identity=tmp/"Local trust"
        separate=tmp/"Unrelated trust"
        for path in (identity,separate):
            subprocess.run([binary,"cert",path],check=True,timeout=10)
        log=tmp/"echo.log"
        with log.open("w") as output, subprocess.Popen(
            [binary,"serve",identity,"0"],stdout=output,stderr=subprocess.STDOUT
        ) as service:
            try:
                port=None
                for _ in range(250):
                    ready=re.search(r"^READY (\d+)$",log.read_text(),re.M)
                    if ready:
                        port=ready.group(1)
                        break
                    assert service.poll() is None, "Echo exited before announcing readiness"
                    time.sleep(.025)
                assert port is not None
                run=subprocess.run([godot,"--headless","--path",str(game),"--script",
                    "res://ant_smoke.gd","--",f"--port={port}",f"--cert={identity/'localhost.pem'}",
                    f"--wrong-cert={separate/'localhost.pem'}"],env=env,text=True,
                    capture_output=True,timeout=35)
                print(run.stdout,end="",flush=True)
                if run.returncode:
                    raise RuntimeError(run.stderr)
                for marker in ("PASS validated TLS","PASS request ID",
                               "PASS unsolicited push A=1 B=0","read count=1; no replay",
                               "wrong name rejected","unrelated trust certificate rejected",
                               "ANT_INTEGRATION_PASS"):
                    assert marker in run.stdout,marker
                observed=log.read_text()
                assert all(m in observed for m in ("DEMO_PUSH_A_WRITTEN","DEMO_PUSH_B_DENIED"))
                assert re.findall(r"^DEMO_WRITE_SEEN$",observed,re.M)==["DEMO_WRITE_SEEN"]
                assert re.findall(r"^DEMO_WRITE_COMMITTED (\d+)$",observed,re.M)==["1"]
            finally:
                if service.poll() is None:
                    service.terminate()
                    try: service.wait(timeout=4)
                    except subprocess.TimeoutExpired: service.kill(); service.wait()
        print(f"KIT_VERIFIED sha256={digest} commit={a.commit} one write attempt; no replay")

if __name__=="__main__":
    main()
