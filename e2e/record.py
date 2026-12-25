"""Runs a command and keeps what it prints, with the time of each piece, as an asciicast: record.py FILE COMMAND…"""
import json, os, subprocess, sys, time

out, command = sys.argv[1], sys.argv[2:]
start = time.time()
with open(out, "w") as cast, subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as run:
    cast.write(json.dumps({"version": 2, "width": 110, "height": 12, "timestamp": start}) + "\n")
    while piece := os.read(run.stdout.fileno(), 65536):
        cast.write(json.dumps([round(time.time() - start, 3), "o", piece.decode(errors="replace")]) + "\n")
        cast.flush()
