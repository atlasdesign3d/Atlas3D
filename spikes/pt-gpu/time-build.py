#!/usr/bin/env python3
"""Run after taking the shared lock; count elapsed wall time, excluding lock wait."""
import resource
import subprocess
import sys
import time
start = time.monotonic()
status = subprocess.call(["nice", "-n", "10", "cargo", *sys.argv[1:]])
print(f"BUILD elapsed_seconds={time.monotonic()-start:.6f} maxrss_KiB={resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss}", flush=True)
sys.exit(status)
