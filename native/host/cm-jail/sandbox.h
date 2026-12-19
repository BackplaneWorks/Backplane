// cm-jail, specialized for one non-JIT Linux worker. Nothing from stdin is
// consumed until all layers and the negative probes have succeeded.
#include <errno.h>
#include <fcntl.h>
#include <linux/audit.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <unistd.h>

#if defined(__x86_64__)
#define WORKER_ARCH AUDIT_ARCH_X86_64
#elif defined(__aarch64__)
#define WORKER_ARCH AUDIT_ARCH_AARCH64
#else
#error Unsupported sandbox
#endif

static void limit(int resource, rlim_t max) {
    struct rlimit cap = {max, max};
    if (setrlimit(resource, &cap)) _exit(91);
}

// Same Landlock ABI negotiation as cm-jail. The worker is already loaded,
// so the ruleset can be empty. No loader or executable exceptions.
static void landlock(void) {
    long abi = syscall(SYS_landlock_create_ruleset, NULL, 0, 1);
    if (abi < 1) _exit(91);
    unsigned fs_bits = abi >= 5 ? 16 : abi >= 3 ? 15 : abi >= 2 ? 14 : 13;
    uint64_t rules[] = {(1ULL << fs_bits) - 1, abi >= 4 ? 3 : 0, abi >= 6 ? 3 : 0};
    size_t size = abi >= 6 ? 24 : abi >= 4 ? 16 : 8;
    long fd = syscall(SYS_landlock_create_ruleset, rules, size, 0);
    if (fd < 0 || syscall(SYS_landlock_restrict_self, fd, 0) || close(fd)) _exit(91);
}

#define ALLOW(n) BPF_JUMP(BPF_JMP|BPF_JEQ|BPF_K, SYS_##n, 0, 1), \
                 BPF_STMT(BPF_RET|BPF_K, SECCOMP_RET_ALLOW)
#define DENY BPF_STMT(BPF_RET|BPF_K, SECCOMP_RET_ERRNO | EPERM)
#define ARG(i) BPF_STMT(BPF_LD|BPF_W|BPF_ABS, offsetof(struct seccomp_data,args[i]))
#define ONLY_FD(n,fd) BPF_JUMP(BPF_JMP|BPF_JEQ|BPF_K, SYS_##n, 0, 4), \
    ARG(0), BPF_JUMP(BPF_JMP|BPF_JEQ|BPF_K, fd, 0, 1), \
    BPF_STMT(BPF_RET|BPF_K, SECCOMP_RET_ALLOW), DENY

static void isolate(pid_t parent) {
    if (parent <= 0 || prctl(PR_SET_PDEATHSIG, SIGKILL, 0, 0, 0) ||
        getppid() != parent || clearenv() || syscall(SYS_close_range, 2, ~0U, 0) ||
        prctl(PR_SET_DUMPABLE, 0, 0, 0, 0) || prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)) _exit(91);
    limit(RLIMIT_CORE, 0);
    limit(RLIMIT_AS, 128u << 20);
    limit(RLIMIT_CPU, 3);
    limit(RLIMIT_NOFILE, 8);
    limit(RLIMIT_FSIZE, 0);
    landlock();
    struct sock_filter insns[] = {
        BPF_STMT(BPF_LD|BPF_W|BPF_ABS, offsetof(struct seccomp_data,arch)),
        BPF_JUMP(BPF_JMP|BPF_JEQ|BPF_K, WORKER_ARCH,1,0),
        BPF_STMT(BPF_RET|BPF_K, SECCOMP_RET_KILL_PROCESS),
        BPF_STMT(BPF_LD|BPF_W|BPF_ABS, offsetof(struct seccomp_data,nr)),
        ONLY_FD(read,0), ONLY_FD(write,1),
        ALLOW(exit_group), ALLOW(exit), ALLOW(rt_sigreturn),
        ALLOW(brk), ALLOW(munmap), ALLOW(mremap), ALLOW(madvise),
#ifdef SYS_poll
        ALLOW(poll),
#endif
        ALLOW(ppoll), ALLOW(clock_gettime), ALLOW(futex),
        BPF_JUMP(BPF_JMP|BPF_JEQ|BPF_K, SYS_mmap,0,5),
        ARG(2), BPF_JUMP(BPF_JMP|BPF_JSET|BPF_K, PROT_EXEC,3,0),
        ARG(3), BPF_JUMP(BPF_JMP|BPF_JSET|BPF_K, MAP_ANONYMOUS,0,1),
        BPF_STMT(BPF_RET|BPF_K, SECCOMP_RET_ALLOW), DENY
    };
    struct sock_fprog prog = {sizeof insns / sizeof insns[0], insns};
    if (prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog)) _exit(91);
}

static void probe(void) {
    if (open("/dev/null",O_RDONLY)!=-1 || errno!=EPERM ||
        socket(AF_INET,SOCK_STREAM,0)!=-1 || errno!=EPERM ||
        syscall(SYS_write,2,"",0)!=-1 || errno!=EPERM ||
        syscall(SYS_read,3,NULL,0)!=-1 || errno!=EPERM ||
        syscall(SYS_getpid)!=-1 || errno!=EPERM || environ) _exit(92);
}
