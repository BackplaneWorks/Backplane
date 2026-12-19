#define _GNU_SOURCE
#include "sandbox.h"
#include "quickjs.h"
#include <arpa/inet.h>
#include <poll.h>
#include <stdio.h>
#include <time.h>

#define MAX_FRAME (1u<<20)
static char buf[MAX_FRAME+1];
static const char bridge[] =
#include "bridge.h"
;
static int64_t deadline, next_check;
static int done, pending, cancelled;



static int64_t now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC,&ts);
    return ts.tv_sec*1000 + ts.tv_nsec/1000000;
}
static int readable(int ms) {
    struct pollfd fd={0,POLLIN,0};
    int n=poll(&fd,1,ms);
    if (n<0) _exit(3);
    return n;
}
static int interrupt(JSContext *ctx, void *opaque) {
    (void)ctx; (void)opaque;
    int64_t t=now();
    if (t>=deadline || done) return 1;
    if (!pending && t>=next_check) {
        next_check=t+1;
        if (readable(0)) return cancelled=1;
    }
    return 0;
}
static void transfer(void *data,size_t n,int output) {
    char *p=data;
    while(n) {
        ssize_t k=output?write(1,p,n):read(0,p,n);
        if(k<=0) _exit(k==0?0:4);
        n-=k; p+=k;
    }
}
static size_t receive(void) {
    uint32_t n;
    transfer(&n,4,0);
    n=ntohl(n);
    if(n>MAX_FRAME) _exit(5);
    transfer(buf,n,0);
    buf[n]=0;
    return n;
}
static void emit(const char *s) {
    size_t len=strlen(s);
    if(len>MAX_FRAME) _exit(6);
    uint32_t n=htonl(len);
    transfer(&n,4,1);
    transfer((void*)s,len,1);
}
static JSValue send_frame(JSContext *ctx,JSValueConst self,int argc,JSValueConst *args) {
    (void)self;
    if(done || argc!=1) return JS_EXCEPTION;
    const char *s=JS_ToCString(ctx,args[0]);
    if(!s) return JS_EXCEPTION;
    if(!strncmp(s,"{\"t\":\"eval_res\"",sizeof "{\"t\":\"eval_res\"" - 1)) done=1;
    else pending++;
    emit(s);
    JS_FreeCString(ctx,s);
    return JS_UNDEFINED;
}
static int64_t integer(JSContext *ctx, JSValue obj,const char *key,int64_t fallback) {
    JSValue val=JS_GetPropertyStr(ctx,obj,key);
    int64_t n=fallback;
    if(JS_IsNumber(val)) JS_ToInt64(ctx,&n,val);
    JS_FreeValue(ctx,val);
    return n;
}
static int type(JSContext *ctx, JSValue obj,const char *key) {
    JSValue v=JS_GetPropertyStr(ctx,obj,"t");
    const char *s=JS_ToCString(ctx,v);
    int ok=s && !strcmp(s,key);
    JS_FreeCString(ctx,s);
    JS_FreeValue(ctx,v);
    return ok;
}
static void run_eval(JSContext *ctx,JSRuntime *rt,JSValue req) {
    int64_t id=integer(ctx,req,"id",0);
    int64_t ms=integer(ctx,req,"timeout_ms",5000);
    int64_t mem=integer(ctx,req,"mem_mb",64);
    if(mem>0 && mem<64) JS_SetMemoryLimit(rt,mem<<20);
    deadline=now()+(ms>0 && ms<=60000?ms:5000);
    next_check=0;
    done=pending=cancelled=0;
    JS_SetInterruptHandler(rt,interrupt,NULL);
    JSValue fn=JS_Eval(ctx,bridge,sizeof bridge-1,"bridge",JS_EVAL_TYPE_GLOBAL);
    JSValue args[]={req,JS_NewCFunction(ctx,send_frame,"send",1)};
    JSValue reply=JS_Call(ctx,fn,JS_UNDEFINED,2,args);
    JS_FreeValue(ctx,args[1]);
    JS_FreeValue(ctx,fn);
    while(!done && !cancelled && now()<deadline && !JS_IsException(reply)) {
        JSContext *job;
        int ran=JS_ExecutePendingJob(rt,&job);
        if(ran<0) break;
        if(ran) continue;
        int wait=deadline-now();
        if(wait<=0 || !readable(wait)) break;
        size_t n=receive();
        JSValue msg=JS_ParseJSON(ctx,buf,n,"rpc");
        if(type(ctx,msg,"shutdown")) _exit(0);
        if(type(ctx,msg,"cancel") && integer(ctx,msg,"id",-1)==id) cancelled=1;
        else if(type(ctx,msg,"call_res") && integer(ctx,msg,"eval_id",-1)==id) {
            if(pending) pending--;
            JSValue result=JS_Call(ctx,reply,JS_UNDEFINED,1,&msg);
            JS_FreeValue(ctx,result);
        }
        JS_FreeValue(ctx,msg);
    }
    JS_SetInterruptHandler(rt,NULL,NULL);
    JS_FreeValue(ctx,reply);
    if(!done) {
        const char *kind=cancelled?"cancelled":now()>=deadline?"timeout":"error";
        snprintf(buf,sizeof buf,"{\"t\":\"eval_res\",\"id\":%lld,\"ok\":false,\"kind\":\"%s\",\"err\":\"%s\"}",(long long)id,kind,kind);
        emit(buf);
    }
}
int main(int argc, char **argv) {
    if (argc != 2) _exit(90);
    isolate((pid_t)strtol(argv[1], NULL, 10));
    probe();
    JSRuntime *rt = JS_NewRuntime();
    if (!rt) _exit(7);
    JS_SetMemoryLimit(rt, 64u << 20);
    JS_SetMaxStackSize(rt, 512u << 10);
    JSContext *ctx = JS_NewContext(rt);
    if (!ctx) _exit(8);
    emit("{\"t\":\"ready\"}");
    size_t len = receive();
    JSValue req = JS_ParseJSON(ctx, buf, len, "request");
    if (JS_IsException(req) || !type(ctx, req, "eval")) _exit(9);
    run_eval(ctx, rt, req);
    // No second request and no finalizers after an untrusted evaluation.
    _exit(0);
}
