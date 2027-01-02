/* One plain GTK window with one WebKitWebView, to compare LiteWolf with the bare engine.
   bare NAME URL [k=v...]: hw=always|never  off=F,F on=F,F (engine features)  js=FILE  dir=DIR  secs=N  warm=1 (watches three videos)  show=1 (the page's title is the window's)  sync=0 (GTK doesn't wait for the desktop after each frame)  text=1 (prints the page after 3 s)
   A page title "PH name" begins a part: the processor time of each of our threads is printed for the part before. "WLMi/n:...~" are the pieces of the answer. */
#include <gtk/gtk.h>
#include <gdk/gdkx.h>
#include <webkit2/webkit2.h>
#include <dirent.h>
#include <string.h>
#include <stdlib.h>
#include <unistd.h>

typedef struct { int pid, tid; char name[20]; double ms; } Thread;
#define MOST 3000
static GHashTable *o;
static const char *name;
static WebKitWebView *v;
static char *parts[64], part[40];
static Thread before[MOST], now[MOST];
static int n_before;
static gint64 since;

static const char *opt(const char *k) { return g_hash_table_lookup(o, k); }

static int parent(int p) {
    char f[64], s[900], *e; int q = -1; FILE *h;
    snprintf(f, sizeof f, "/proc/%d/stat", p);
    if (!(h = fopen(f, "r"))) return -1;
    s[fread(s, 1, 899, h)] = 0; fclose(h);
    if ((e = strrchr(s, ')'))) sscanf(e + 2, "%*c %d", &q);
    return q;
}
static int threads(Thread *x) {
    int n = 0, me = getpid(); struct dirent *e, *u; DIR *d = opendir("/proc"), *g;
    while ((e = readdir(d))) {
        int p = atoi(e->d_name), q = p, k = 0; char f[99];
        if (!p) continue;
        while (q > 1 && q != me && k++ < 9) q = parent(q);
        if (q != me) continue;
        snprintf(f, sizeof f, "/proc/%d/task", p);
        if (!(g = opendir(f))) continue;
        while ((u = readdir(g))) {
            int t = atoi(u->d_name); unsigned long long ns = 0; FILE *h; Thread *r = x + n;
            if (!t || n == MOST) continue;
            snprintf(f, sizeof f, "/proc/%d/task/%d/schedstat", p, t);
            if (!(h = fopen(f, "r"))) continue;
            if (fscanf(h, "%llu", &ns) != 1) ns = 0;
            fclose(h);
            r->pid = p; r->tid = t; r->ms = ns / 1e6; r->name[0] = 0;
            snprintf(f, sizeof f, "/proc/%d/task/%d/comm", p, t);
            if ((h = fopen(f, "r"))) { if (fgets(r->name, 20, h)) r->name[strcspn(r->name, "\n")] = 0; fclose(h); }
            n++;
        }
        closedir(g);
    }
    closedir(d);
    return n;
}
static void begin(const char *p) {
    static char key[MOST][48]; static double sum[MOST];
    int n = threads(now), m = 0; gint64 t = g_get_monotonic_time(); double ms = (t - since) / 1e3;
    if (part[0]) {
        for (int i = 0; i < n; i++) {
            double was = 0; char k[48]; int z;
            for (int j = 0; j < n_before; j++) if (before[j].tid == now[i].tid) was = before[j].ms;
            snprintf(k, sizeof k, "%s%s", now[i].pid == getpid() ? "WINDOW:" : "", now[i].name);
            for (z = 0; z < m && strcmp(key[z], k); z++);
            if (z == m) { strcpy(key[m], k); sum[m++] = 0; }
            sum[z] += now[i].ms - was;
        }
        printf("  %s, %s: busy %%:", name, part);
        for (int r = 0; r < 12; r++) {
            int q = 0;
            for (int i = 0; i < m; i++) if (sum[i] > sum[q]) q = i;
            if (!m || sum[q] / ms < .005) break;
            printf(" %s=%.0f", key[q], 100 * sum[q] / ms); sum[q] = -1;
        }
        puts(""); fflush(stdout);
    }
    memcpy(before, now, sizeof now); n_before = n; since = t; g_strlcpy(part, p, sizeof part);
}
static gboolean late(gpointer x) { printf("%s no answer, title %s\n", name, webkit_web_view_get_title(v)); gtk_main_quit(); return 0; }
static void title(GObject *q, GParamSpec *p, gpointer u) {
    const char *t = webkit_web_view_get_title(v); int i, n, k;
    if (!t) return;
    if (opt("show")) gtk_window_set_title(GTK_WINDOW(gtk_widget_get_toplevel(GTK_WIDGET(v))), t);
    if (!strncmp(t, "PH ", 3)) begin(t + 3);
    if (sscanf(t, "WLM%d/%d:", &i, &n) != 2 || i < 0 || i >= n || n > 64 || t[strlen(t) - 1] != '~') return;
    t = strchr(t, ':') + 1;
    if (!parts[i]) parts[i] = g_strndup(t, strlen(t) - 1);
    for (k = 0; k < n && parts[k]; k++);
    if (k < n) return;
    printf("%s ", name);
    for (k = 0; k < n; k++) printf("%s", parts[k]);
    puts(""); gtk_main_quit();
}
static void got(GObject *x, GAsyncResult *r, gpointer u) {
    JSCValue *j = webkit_web_view_evaluate_javascript_finish(v, r, 0);
    if (j) puts(jsc_value_to_string(j));
    gtk_main_quit();
}
static gboolean text(gpointer x) { webkit_web_view_evaluate_javascript(v, "document.body.innerText", -1, 0, 0, 0, got, 0); return 0; }
static gboolean warm(gpointer x) {
    static const char *s[] = { "dQw4w9WgXcQ", "9bZkp7q19f0", "jNQXAC9IVRw" }; static int i;
    if (i == 3) { gtk_main_quit(); return 0; }
    webkit_web_view_load_uri(v, g_strconcat("https://www.youtube.com/watch?v=", s[i++], NULL));
    return 1;
}
int main(int c, char **g) {
    o = g_hash_table_new(g_str_hash, g_str_equal);
    for (int i = 3; i < c; i++) { char *e = strchr(g[i], '='); if (e) { *e = 0; g_hash_table_insert(o, g[i], e + 1); } }
    name = g[1]; gtk_init(0, 0);
    const char *dir = opt("dir") ? opt("dir") : "bare-data"; char *js;
    if (!g_path_is_absolute(dir)) dir = g_build_filename(g_get_current_dir(), dir, NULL);
    WebKitWebContext *x = webkit_web_context_new_with_website_data_manager(webkit_website_data_manager_new("base-data-directory", dir, "base-cache-directory", dir, NULL));
    webkit_cookie_manager_set_persistent_storage(webkit_web_context_get_cookie_manager(x), g_build_filename(dir, "cookies", NULL), WEBKIT_COOKIE_PERSISTENT_STORAGE_SQLITE);
    WebKitUserContentManager *m = webkit_user_content_manager_new();
    if (opt("js") && g_file_get_contents(opt("js"), &js, 0, 0)) webkit_user_content_manager_add_script(m, webkit_user_script_new(js, 1, 0, 0, 0));
    v = g_object_new(WEBKIT_TYPE_WEB_VIEW, "web-context", x, "user-content-manager", m, "website-policies", webkit_website_policies_new_with_policies("autoplay", WEBKIT_AUTOPLAY_ALLOW, NULL), NULL);
    webkit_web_view_set_is_muted(v, 1);
    WebKitSettings *s = webkit_web_view_get_settings(v);
    if (opt("hw")) webkit_settings_set_hardware_acceleration_policy(s, !strcmp(opt("hw"), "never") ? WEBKIT_HARDWARE_ACCELERATION_POLICY_NEVER : WEBKIT_HARDWARE_ACCELERATION_POLICY_ALWAYS);
    WebKitFeatureList *fl = webkit_settings_get_all_features();
    for (gsize i = 0; i < webkit_feature_list_get_length(fl); i++) {
        WebKitFeature *f = webkit_feature_list_get(fl, i); const char *id = webkit_feature_get_identifier(f);
        for (int k = 0; k < 2; k++) {
            const char *l = opt(k ? "on" : "off");
            if (l && g_strv_contains((const char *const *)g_strsplit(l, ",", 0), id)) webkit_settings_set_feature_enabled(s, f, k);
        }
    }
    g_signal_connect(v, "notify::title", G_CALLBACK(title), 0);
    GtkWidget *w = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(w), "engine check"); gtk_window_set_default_size(GTK_WINDOW(w), 1552, 868); gtk_window_set_focus_on_map(GTK_WINDOW(w), 0);
    gtk_container_add(GTK_CONTAINER(w), GTK_WIDGET(v)); gtk_widget_realize(w);
    if (opt("sync") && *opt("sync") == '0') gdk_x11_window_set_frame_sync_enabled(gtk_widget_get_window(w), FALSE);
    gtk_widget_show_all(w);
    if (opt("warm")) { warm(0); g_timeout_add(12000, warm, 0); } else webkit_web_view_load_uri(v, g[2]);
    if (opt("text")) g_timeout_add(3000, text, 0);
    g_timeout_add_seconds(opt("secs") ? atoi(opt("secs")) : 75, late, 0);
    gtk_main();
    return 0;
}
