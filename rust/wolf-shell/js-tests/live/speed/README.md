# How fast is YouTube's home page?

Measures the same page in LiteWolf, in the bare engine (WebKitGTK in a plain window) and in Firefox, each in a throwaway profile, signed out. Linux with X11 only; not part of CI. A window opens; nobody has to touch it.

```sh
cp -r . /tmp/speed && cd /tmp/speed     # the profiles are made beside the scripts: delete the folder afterwards
gcc -shared -fPIC -o shim.so shim.c -ldl
python3 litewolf.py /usr/bin/litewolf warm as-it-is no-dmabuf,WEBKIT_DISABLE_DMABUF_RENDERER=1 no-scripts,SHIM_OFF=all no-dimming,SHIM_OFF=dim
python3 engine.py engine warm=1 && python3 engine.py engine
node firefox.js 2
```

`warm` watches three videos first: without a history the signed-out home page is empty. `SHIM_OFF` leaves out `dim`, `youtube`, `other` (the small scripts), `filters` (blocking) or `all`. `SHIM_DIM=FILE` and `SHIM_YOUTUBE=FILE` put another version of a script in the place of the built-in one.

`first` and `full`: milliseconds until the first picture, and until every picture in view is there. `scroll`: the time between two frames while the page moves down for 7 seconds and loads more; `back`: on the way up again, where everything is there already.
