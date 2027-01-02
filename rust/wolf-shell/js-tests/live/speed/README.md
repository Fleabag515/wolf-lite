# How fast is YouTube's home page?

Measures the same page in LiteWolf, in the bare engine (WebKitGTK in a plain window) and in Firefox, each in a throwaway profile, signed out. Linux with X11 only; not part of CI.

On a PC, all of it in one go, in turns (the top of the file says what it does and doesn't do):

```sh
bash onpc.sh ~/Downloads/wolf-shell            # 3 rounds, about 25 minutes, then a table
MENUS=1 HOVER=6 bash onpc.sh ~/Downloads/wolf-shell   # and the menus and hover previews (this moves the mouse)
```

Single parts:

```sh
cp -r . /tmp/speed && cd /tmp/speed     # the profiles are made beside the scripts: delete the folder afterwards
W="$(pkg-config --cflags --libs webkit2gtk-4.1)"; gcc -shared -fPIC -o shim.so shim.c -ldl $W; gcc -o bare bare.c $W
python3 litewolf.py /usr/bin/litewolf warm as-it-is cpu-paints,WEBKIT_SKIA_ENABLE_CPU_RENDERING=1 no-scripts,SHIM_OFF=all no-dimming,SHIM_OFF=dim
python3 litewolf.py /usr/bin/litewolf previews,HOVER=6 a-video,VIDEO=aqz-KE-bpKQ
./bare bare x warm=1 && ./bare bare https://www.youtube.com/ js=measure.js
python3 hover.py bare 6
node firefox.js 2
./bare pace file://$PWD/pace.html      # nearly nothing to draw: how fast can pictures come at all?
```

`warm` watches three videos first: without a history the signed-out home page is empty. `SHIM_OFF` leaves out `dim`, `youtube`, `other` (the small scripts), `filters` (blocking) or `all`. `SHIM_DIM=FILE` and `SHIM_YOUTUBE=FILE` put another version of a script in the place of the built-in one.

`first` and `full`: milliseconds until the first picture, and until every picture in view is there. `scroll`: the time between two frames while the page moves down for 7 seconds and loads more; `back`: on the way up again, where everything is there already. `busy %`: how much of the time each thread worked (`WINDOW:` is LiteWolf's own process, the others are the engine's). `SHOWN`: the time between two pictures the window really drew. `table.py` makes a table of it all.

## What is known (WebKitGTK 2.52.6)

- On X11 with GTK 3 every picture that the graphics card made is read back into memory, and the window draws it from there. The page's next frame isn't begun before that is done: what doesn't fit into 1/60 s takes 2/60.
- `WEBKIT_DISABLE_DMABUF_RENDERER=1` avoids that and scrolls best, but isn't for use: the whole program crashes when YouTube plays a video. With the policy `NEVER` instead, a page with a video stays blank. Both happen in the bare engine too.
- LiteWolf's own process is busy for about 5 % of the time while a page scrolls, much like the bare window's. None of its page scripts made a difference to the mean.
