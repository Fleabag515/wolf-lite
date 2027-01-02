/* measuring only: adds page.js to the pages of a throwaway program; NOYT=1 leaves out its YouTube script, OLDBAR=1 lets
   the toolbar be drawn by the graphics card, as before 0.4.4. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <webkit2/webkit2.h>
static char *file(const char *p) { FILE *f = p ? fopen(p, "rb") : 0; if (!f) return strdup(""); char *b = calloc(1, 1 << 16); if (fread(b, 1, (1 << 16) - 1, f) == 0) *b = 0; fclose(f); return b; }
static char *pick(const char *s) {
  if (getenv("NOYT") && strstr(s, "ytInitialPlayerResponse")) { fprintf(stderr, "SHIM: YouTube script left out\n"); return strdup(";"); }
  if (!strstr(s, "defineProperty(window, 'ipc'")) return strdup(s);
  char *more = file(getenv("PAGE_JS")), *o = malloc(strlen(s) + strlen(more) + 4);
  sprintf(o, "%s;\n%s", s, more); free(more); return o;
}
WebKitUserScript *webkit_user_script_new(const char *s, WebKitUserContentInjectedFrames f, WebKitUserScriptInjectionTime t, const char *const *a, const char *const *b) {
  WebKitUserScript *(*next)(const char *, WebKitUserContentInjectedFrames, WebKitUserScriptInjectionTime, const char *const *, const char *const *) = dlsym(RTLD_NEXT, __func__);
  char *o = pick(s); WebKitUserScript *r = next(o, f, t, a, b); free(o); return r;
}
void webkit_settings_set_hardware_acceleration_policy(WebKitSettings *w, WebKitHardwareAccelerationPolicy p) {
  void (*next)(WebKitSettings *, WebKitHardwareAccelerationPolicy) = dlsym(RTLD_NEXT, __func__);
  if (getenv("OLDBAR")) fprintf(stderr, "SHIM: the toolbar keeps the card\n"); else next(w, p);
}
