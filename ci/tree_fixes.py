#!/usr/bin/env python3
"""Fix the source tree after bsys6's `source` stage (CI + local).

1. Relocate the wolf.blocking.first_party pref block so the StaticPrefList
   generator's non-decreasing first-dotted-segment group order holds
   (privacy ... widget < wolf < zoom).
2. Declare the "wolf" group in modules/libpref/moz.build pref_groups so the
   generator emits StaticPrefs_wolf.h.

Both exist because the current tarball predates the order-correct patches;
folding these into patch 0002 + regenerating the tarball is the tracked
follow-up (PLAN §6), after which this script is deleted.
"""
import os
import re

tree = os.path.join(os.environ["WORKDIR"], "librewolf-" + os.environ["VERSION"])

# 1) relocate the wolf pref block before the zoom group
path = os.path.join(tree, "modules/libpref/init/StaticPrefList.yaml")
src = open(path, encoding="utf-8").read()
m = re.search(r"- name: wolf\.blocking\.first_party\n(?:[ \t].*\n?)+", src)
if m:
    block = m.group(0)
    src = src.replace(block, "")
    anchor = src.find("- name: zoom.maxPercent")
    assert anchor != -1, "zoom.maxPercent anchor missing"
    src = src[:anchor] + "# WolfLite first-party blocking (group 'wolf' sorts between 'widget' and 'zoom')\n" + block + "\n" + src[anchor:]
    open(path, "w", encoding="utf-8", newline="\n").write(src)
    print("relocated wolf.blocking.first_party before the zoom group")

# 2) declare the wolf generated headers in modules/libpref/moz.build
mb = os.path.join(tree, "modules/libpref/moz.build")
s = open(mb, encoding="utf-8").read()
if '"wolf"' not in s:
    assert '\n    "widget",\n    "zoom",' in s, "pref_groups anchor missing"
    s = s.replace('\n    "widget",\n    "zoom",', '\n    "widget",\n    "wolf",\n    "zoom",')
    open(mb, "w", encoding="utf-8", newline="\n").write(s)
    print("declared wolf in pref_groups (StaticPrefs_wolf.h will be generated)")
else:
    print("wolf already in pref_groups")
