"""Capture an existing build on Hyprland 0.57 (Lua dispatch API).

Usage: python capture-adaptive.py wide 1920x1080 adaptive-properties 1
Only the window belonging to the spawned test process is changed.
Set ATLAS_BENCH=120 for a benchmark instead of a screenshot.
"""
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import time

name, size, setup, zoom = sys.argv[1:]
width, height = map(float, size.split("x"))
scale = float(zoom)
output = Path(f"/tmp/127-{name}.png")
output.unlink(missing_ok=True)
env = os.environ.copy()
env.update(ATLAS_SHOT=str(output), ATLAS_SIZE=size, ATLAS_SETUP=setup,
           ATLAS_ZOOM=zoom, ATLAS_LANG="es")
hypr = ["hyprctl", "-i", os.environ.get("ATLAS_HYPR_INSTANCE", "0")]
with open(f"/tmp/127-{name}.log", "w") as log:
    process = subprocess.Popen(["target/debug/atlas3d"], env=env, stdout=log, stderr=log)
    try:
        deadline = time.monotonic() + 20
        found = False
        while process.poll() is None and time.monotonic() < deadline:
            clients = json.loads(subprocess.check_output(hypr + ["clients", "-j"]))
            own = next((c for c in clients if c["pid"] == process.pid), None)
            if own:
                address = "address:" + own["address"]
                code = (f'local w=assert(hl.get_window("{address}")); '
                        'hl.dispatch(hl.dsp.window.float({action="on",window=w})); '
                        f'hl.dispatch(hl.dsp.window.resize({{x={round(width*scale)},'
                        f'y={round(height*scale)},window=w}}))')
                subprocess.run(hypr + ["eval", code], check=True, stdout=subprocess.DEVNULL)
                found = True
                break
            time.sleep(0.05)
        if not found:
            raise RuntimeError("Test window was not found")
        process.wait(timeout=120)
        if process.returncode:
            raise RuntimeError(f"Application exited with {process.returncode}")
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=10)
if "ATLAS_BENCH" not in env:
    actual = struct.unpack(">II", output.read_bytes()[16:24])
    expected = (int(width * scale), int(height * scale))
    if actual != expected:
        raise RuntimeError(f"Framebuffer capture size {actual}, expected {expected}")
    print(f"{output}: {actual}")
