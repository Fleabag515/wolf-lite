# Live checks

The tests one folder up run the page scripts against fake pages. These run them in a real browser engine. None is part of CI.

They use a hidden, muted Edge or Chrome on a throwaway profile: no window, no sound, and none of your own browser's data. They need Node 22 or newer. Set `WL_BROWSER` to a browser's path if none is found.

```sh
cd rust
node wolf-shell/js-tests/live/dim-live.js                # dimming, on a local test page (no network)
node wolf-shell/js-tests/live/dim-pages.js               # dimming, on 85 or so kinds of pages (dim-cases.js), and while pages change (dim-changes.js)
node wolf-shell/js-tests/live/dim-pages.js big=1         # ...and how long it takes on a very big one
node wolf-shell/js-tests/live/youtube-live.js            # ad removal, on real YouTube
node wolf-shell/js-tests/live/youtube-live.js probe=1    # ...and show what YouTube sent
node wolf-shell/js-tests/live/youtube-live.js help       # every option
```

On Linux `dim-pages.js` can also look at WolfLite itself, whose web engine differs (it needs xdotool and ImageMagick):

```sh
xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session -- node wolf-shell/js-tests/live/dim-pages.js app=target/debug/wolf-shell
```

A kind of page that isn't dimmed well is one more line in `dim-cases.js`: the page, and which color must be where. What has to happen, or not to happen, while a page is used goes into `dim-changes.js`: a function that runs in the page, and what it must return. `dim=<file>` runs another version of the script, to compare.

## When YouTube's ads or slow starts come back

YouTube changes how it delivers ads, and how it spots ad blockers, every so often. `youtube-live.js` loads real YouTube, signed out, with WolfLite's scripts injected at document start the way the shell injects them. It opens a video by address, clicks a few more, and prints one line per video: `ok`, `AD`, `SLOW` or `NOT PLAYING`.

With `probe=1` it also prints, for each video:

- **the request** as it left, with WolfLite's no-ads flag in its `params`;
- **the reply as YouTube sent it**: its size, whether the video can be played, and which ad fields it had;
- **the reply as YouTube's page read it**, after WolfLite's cleaning: a real reply must have no ad fields left;
- **YouTube's made-up test replies**, which must come back untouched. If one is edited, YouTube knows a blocker is there.

Things to try, in this order:

1. **Is it WolfLite or YouTube?** Compare with the last version that worked:
   `git show <commit>:rust/wolf-shell/assets/youtube.js > old.js`, then `youtube=old.js`. `youtube=none` shows YouTube with no ad removal at all.
2. **Is a flag refused?** A refused flag is answered `UNPLAYABLE`, and the probe shows the script moving on to the next one. `flags=a,b` tries other flags without editing the script, and `flags=` uses none (ads removed, slow starts).
3. **Did ad fields get through?** "ADS LEFT IN" on a reply the page read means a field or an address changed: see `AD_KEYS` and `AD_PATH` in `youtube.js`.
4. **Was a made-up test reply edited?** "EDITED" means a hook touched data it shouldn't have.

A brand-new profile gets one reload from YouTube itself on its first page (about 2 s), and an ad is due on its first video, which makes it a good test.

## What these don't cover

The app itself: the pop-out player, hover previews and a signed-in profile. For those, a test copy of WolfLite can be driven through its local API with no mouse or keys: `/api/tabs/navigate` opens an address, and `/api/watching` reports the playing video's position and length.
