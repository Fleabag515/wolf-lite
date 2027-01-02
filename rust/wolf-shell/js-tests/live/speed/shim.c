/* measuring only: adds measure.js to the pages of a throwaway program and can leave out its page scripts or blocking */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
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
void*webkit_user_script_new(const char*s,int f,int t,const char*const*a,const char*const*b){static void*(*r)(const char*,int,int,const char*const*,const char*const*);if(!r)r=dlsym(RTLD_NEXT,__func__);char*o=pick(s);void*p=r(o,f,t,a,b);free(o);return p;}
void*webkit_user_script_new_for_world(const char*s,int f,int t,const char*w,const char*const*a,const char*const*b){static void*(*r)(const char*,int,int,const char*,const char*const*,const char*const*);if(!r)r=dlsym(RTLD_NEXT,__func__);char*o=pick(s);void*p=r(o,f,t,w,a,b);free(o);return p;}
void webkit_user_content_manager_add_filter(void*m,void*f){static void(*r)(void*,void*);if(!r)r=dlsym(RTLD_NEXT,__func__);if(getenv("SHIM_SAY"))fprintf(stderr,"FILTER\n");if(!off("filters"))r(m,f);}
