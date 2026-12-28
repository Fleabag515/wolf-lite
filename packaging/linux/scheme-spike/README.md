# Experiment: WolfLite's own pages from `wolf://` (no-port stage 4, not for merging)

`WOLFLITE_SCHEME=1 wolf-shell` serves the toolbar and WolfLite's own pages in the process, from
`wolf://localhost`, instead of the port (which still listens). `WOLFLITE_SCHEME=wry` does it
with wry's own custom protocols. The code is in `rust/wolf-shell/src/scheme_linux.rs`, the gate
in `rust/wl-demo/src/lib.rs` (`Via::Scheme`).

Run with `xvfb-run -a -s "-screen 0 1400x900x24" dbus-run-session -- python3 X.py <wolf-shell>`:

- `hostile.py <bin> [reg] [gate]`: some 60 ways for a website to get at the scheme. `secure off`
  shows what reaches it unprotected; `secure,isolated off` and `secure on` try each half of
  the protection alone.
- `own.py <bin> [1|wry|off]`: what WolfLite's pages can do there, and what their requests look like.
- `flow.py <bin> [1|off]`: using it. `private.py <bin> [tor]`, `old.py <bin>`, `speed.py <bin>`.

`LAB_PORT` (8551) and the port 100 above it have to be free.
