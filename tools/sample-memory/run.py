#!/usr/bin/env python3
"""Run each memory case in an independent process; emit JSON lines to stdout."""
import json
import os
import subprocess
import sys

binary, label = sys.argv[1:3]
cases = [(352,1,0,1),(352,1,1,1),(352,1,2,1),(352,1,2,4),
         (352,4,2,1),(352,1,9,1),(2048,1,0,1),(2048,1,1,1),(2048,1,2,4),
         (2048,2,2,1),(2048,1,9,1)]
if len(sys.argv)>3:
    cases=[cases[int(sys.argv[3])]]
for dim,sources,selectors,panels in cases:
    for repetition in range(3):
        env=dict(os.environ, MEMORY_DIM=str(dim), MEMORY_SOURCES=str(sources),
                 MEMORY_SELECTORS=str(selectors), MEMORY_PANELS=str(panels))
        result=subprocess.run([binary,"sample_memory_measurement::sample_memory_measurement",
                               "--ignored","--nocapture","--test-threads=1"],
                              env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
        if result.returncode:
            print(result.stdout,file=sys.stderr)
            raise SystemExit(result.returncode)
        for line in result.stdout.splitlines():
            if "MEMORY " in line:
                row=json.loads(line.split("MEMORY ",1)[1])
                row.update(label=label,dim=dim,sources=sources,selectors=selectors,
                           panels=panels,repetition=repetition+1)
                print(json.dumps(row),flush=True)
