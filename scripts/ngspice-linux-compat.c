// Keep the x86-64 solver compatible with glibc 2.35 on Ubuntu 22.04.
// Use the pre-C23 number parsers and the same fmod ABI as the editor.
#include <stdarg.h>
#include <stdio.h>
extern double old_fmod(double,double);
__asm__(".symver old_fmod, fmod@GLIBC_2.2.5");
double __wrap_fmod(double x, double y) {return old_fmod(x,y);}
extern long old_strtol(const char *, char **, int);
__asm__(".symver old_strtol, strtol@GLIBC_2.2.5");
long __wrap___isoc23_strtol(const char *s, char **end, int base) {return old_strtol(s,end,base);}
extern int old_vsscanf(const char*, const char*, va_list);
__asm__(".symver old_vsscanf, __isoc99_vsscanf@GLIBC_2.7");
extern int old_vfscanf(FILE*, const char*, va_list);
__asm__(".symver old_vfscanf, __isoc99_vfscanf@GLIBC_2.7");
int __wrap___isoc23_sscanf(const char* s,const char* f,...) {
    va_list a; va_start(a,f); int r=old_vsscanf(s,f,a); va_end(a); return r;
}
int __wrap___isoc23_fscanf(FILE *s,const char* f,...) {
    va_list a; va_start(a,f); int r=old_vfscanf(s,f,a); va_end(a); return r;
}
extern unsigned long old_strtoul(const char *, char **, int);
__asm__(".symver old_strtoul, strtoul@GLIBC_2.2.5");
unsigned long __wrap___isoc23_strtoul(const char *s, char **end, int base) {return old_strtoul(s,end,base);}
#include <unistd.h>
#include <stdlib.h>
unsigned int __wrap_arc4random(void) {
    unsigned int value;
    if (getentropy(&value, sizeof value)) abort();
    return value;
}
