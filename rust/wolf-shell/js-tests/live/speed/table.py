"""The answers of litewolf.py, bare and firefox.js as a table: table.py FILE. Several runs of one case ("name-1", "name-2") stand in one line."""
import json, re, sys
rows = {}
shown, empty = {}, []
for l in open(sys.argv[1], errors="replace"):
    if l.startswith("SHOWN "):
        _, n, part, count, *ms = l.split(); shown.setdefault((re.sub(r"-\d+$", "", n), part), []).append([float(x) for x in ms])
    m = re.match(r"(\S+) (\{.*?\})( card (\S+) .*)?$", l)
    if m and '"items":0,' in m[2]: empty.append(m[1]); continue
    if m and '"back"' in m[2]: rows.setdefault(re.sub(r"-\d+$", "", m[1]), []).append(json.loads(m[2]) | {"card": m[4]})
mid = lambda a: sorted(a)[(len(a) - 1) // 2]
print("ms a frame, mean/median/95 % are below; the middle of the runs, then each run's mean. 'seen': between two pictures the window really drew\n")
for n, r in rows.items():
    out = [f"{n:22}{len(r)} runs"]
    for k, what in (("scroll", "down"), ("back", "back")):
        out.append(f"{what} " + "/".join(f"{mid([x[k][s] for x in r]):g}" for s in ("mean", "median", "p95")) + " (" + " ".join(f"{x[k]['mean']:g}" for x in r) + ")" + ("  seen " + "/".join(f"{mid(c):g}" for c in zip(*shown[n, what])) if (n, what) in shown else ""))
    print("  ".join(f"{o:62}" if i else o for i, o in enumerate(out)), "full picture after", mid([x["full"] for x in r]), "cards", mid([x["items"] for x in r]))
if empty: print("\nleft out, because YouTube showed no videos:", *empty)
