/* measuring only: adds measure.js to the pages of a throwaway program and can leave out its page scripts or blocking;
   and says in the file SHIM_SHOWN how often the window really drew the page while measure.js was at each part (a page
   may be told to go on without its last picture having been shown). */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <gtk/gtk.h>
#include <webkit2/webkit2.h>
static double at[20000]; static int draws; static char part[16];
static int up(const void*a,const void*b){double d=*(const double*)a-*(const double*)b;return d<0?-1:d>0;}
static gboolean drawn(GtkWidget*w,void*cr,gpointer u){
  const char*t=webkit_web_view_get_title(WEBKIT_WEB_VIEW(w));
  if(!t||strncmp(t,"PH ",3))return FALSE;
  if(strcmp(t+3,part)){
    FILE*f=draws>2?fopen(getenv("SHIM_SHOWN"),"a"):0;
    if(f){int k=draws-1;double all=at[k]-at[0];for(int i=0;i<k;i++)at[i]=at[i+1]-at[i];qsort(at,k,sizeof*at,up);
      fprintf(f,"SHOWN %s %s %d %.1f %.0f %.0f\n",getenv("SHIM_NAME"),part,k,all/k,at[k/2],at[(int)(k*.95)]);fclose(f);}
    draws=0;g_strlcpy(part,t+3,sizeof part);}
  if(draws<20000)at[draws++]=g_get_monotonic_time()/1e3;
  return FALSE;}
static gboolean loads(GSignalInvocationHint*h,guint n,const GValue*v,gpointer u){
  GObject*w=g_value_get_object(v);
  if(!g_object_get_data(w,"shim")){g_object_set_data(w,"shim",w);g_signal_connect(w,"draw",G_CALLBACK(drawn),0);}
  return TRUE;}
static void watch(void){static int on;if(on++||!getenv("SHIM_SHOWN"))return;g_type_class_ref(WEBKIT_TYPE_WEB_VIEW);g_signal_add_emission_hook(g_signal_lookup("load-changed",WEBKIT_TYPE_WEB_VIEW),0,loads,0,0);}
static char *extra; 
static char *readf(const char*p){FILE*f=p?fopen(p,"rb"):0;if(!f)return strdup("");fseek(f,0,2);long n=ftell(f);rewind(f);char*b=malloc(n+1);n=fread(b,1,n,f);b[n]=0;fclose(f);return b;}
static int off(const char*w){const char*s=getenv("SHIM_OFF");return s&&(strstr(s,"all")||strstr(s,w));}
static char *pick(const char*s){
  int ipc=strstr(s,"defineProperty(window, 'ipc'")!=0;
  const char*k= strstr(s,"__wlDim=")||strstr(s,"__wlDim =")?"dim":strstr(s,"ytInitialPlayerResponse")?"youtube":"other";
  if(strstr(s,"WL_TAB_ID="))k="vars";
  if(ipc){if(!extra)extra=readf(getenv("SHIM_JS"));char*o=malloc(strlen(s)+strlen(extra)+4);sprintf(o,"%s;\n%s",s,extra);return o;}
  if(getenv("SHIM_SAY"))fprintf(stderr,"SCRIPT %s %zu %.70s\n",k,strlen(s),s);
  if(strcmp(k,"vars")&&off(k))return strdup(";");
  if(!strcmp(k,"dim")&&getenv("SHIM_DIM"))return readf(getenv("SHIM_DIM"));
  if(!strcmp(k,"youtube")&&getenv("SHIM_YOUTUBE"))return readf(getenv("SHIM_YOUTUBE"));
  return strdup(s);}
WebKitUserScript*webkit_user_script_new(const char*s,WebKitUserContentInjectedFrames f,WebKitUserScriptInjectionTime t,const char*const*a,const char*const*b){static void*(*r)(const char*,int,int,const char*const*,const char*const*);watch();if(!r)r=dlsym(RTLD_NEXT,__func__);char*o=pick(s);void*p=r(o,f,t,a,b);free(o);return p;}
WebKitUserScript*webkit_user_script_new_for_world(const char*s,WebKitUserContentInjectedFrames f,WebKitUserScriptInjectionTime t,const char*w,const char*const*a,const char*const*b){static void*(*r)(const char*,int,int,const char*,const char*const*,const char*const*);if(!r)r=dlsym(RTLD_NEXT,__func__);char*o=pick(s);void*p=r(o,f,t,w,a,b);free(o);return p;}
void webkit_user_content_manager_add_filter(WebKitUserContentManager*m,WebKitUserContentFilter*f){static void(*r)(void*,void*);if(!r)r=dlsym(RTLD_NEXT,__func__);if(getenv("SHIM_SAY"))fprintf(stderr,"FILTER\n");if(!off("filters"))r(m,f);}
