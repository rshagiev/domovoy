from pathlib import Path
import csv
from statistics import median

def rows(name):
    with (Path(__file__).parent / name).open() as f:
        return list(csv.DictReader(f))

data = rows("packet-cost.csv")
base, fast = [median(int(v) for row in data if row['build'] == build
                     for k, v in row.items() if k.endswith('_us')) for build in ('base','fast')]
assert (base, fast) == (557361,81906.5)
print(f"SRTP {base / fast:.2f}x")
candidate = [r for r in rows("stream.csv") if r["condition"].startswith("candidate")]
assert sum(int(r["rtp_packets"]) for r in candidate) == 171253
assert sum(int(r["seconds"]) for r in candidate) == 353
for r in rows("measurements.csv"):
    print(r["experiment"],r["metric"],f'{100*(float(r["after"])/float(r["before"])-1):+.1f}%')
