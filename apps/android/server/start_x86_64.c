/*
 * Where the server begins on a phone when it is built with the C library of ordinary Linux.
 *
 * Android lets an app's programs make only the calls to the kernel its own C library makes, and
 * ends a program that makes another one with the signal SIGSYS. The C library of ordinary Linux
 * makes two kinds of those: some it can do without where the kernel says it does not know them
 * (set_robust_list, rseq), the first before anything of the program runs; and, on this kind of
 * processor only, older calls that have a newer form (poll, rename, ...). So this entry sets a
 * handler for the signal and goes on to the usual entry: the handler makes the newer call in the
 * place of the older one, and answers "not known" to all others.
 *
 * Linked with `-Wl,-e,phone_start,--wrap=__clone3`. Nothing in the handler may need the C library,
 * which is not set up yet when it is first asked. To be compiled with `-fno-stack-protector`.
 */
#include <errno.h>
#include <signal.h>
#include <sys/syscall.h>
#include <ucontext.h>

#define HERE -100       /* AT_FDCWD */
#define FOLDER 0x200    /* AT_REMOVEDIR */
#define NOT_THROUGH 0x100 /* AT_SYMLINK_NOFOLLOW */

static long call(long number, long a, long b, long c, long d, long e, long f) {
    register long r10 __asm__("r10") = d;
    register long r8 __asm__("r8") = e;
    register long r9 __asm__("r9") = f;
    long answer;
    __asm__ volatile("syscall" : "=a"(answer) : "a"(number), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9)
                     : "rcx", "r11", "memory");
    return answer;
}

__attribute__((visibility("hidden"), used)) void phone_not_allowed(int which, siginfo_t *what, void *where) {
    greg_t *all = ((ucontext_t *)where)->uc_mcontext.gregs;
    long a = all[REG_RDI], b = all[REG_RSI], c = all[REG_RDX], d = all[REG_R10];
    long answer = -ENOSYS;
    (void)which;
    switch (what->si_syscall) {
    case SYS_poll: {
        long until[2] = {c / 1000, c % 1000 * 1000000};
        answer = call(SYS_ppoll, a, b, c < 0 ? 0 : (long)until, 0, 8, 0);
        break;
    }
    case SYS_epoll_wait: answer = call(SYS_epoll_pwait, a, b, c, d, 0, 8); break;
    case SYS_epoll_create: answer = call(SYS_epoll_create1, 0, 0, 0, 0, 0, 0); break;
    case SYS_open: answer = call(SYS_openat, HERE, a, b, c, 0, 0); break;
    case SYS_stat: answer = call(SYS_newfstatat, HERE, a, b, 0, 0, 0); break;
    case SYS_lstat: answer = call(SYS_newfstatat, HERE, a, b, NOT_THROUGH, 0, 0); break;
    case SYS_access: answer = call(SYS_faccessat, HERE, a, b, 0, 0, 0); break;
    case SYS_rename: answer = call(SYS_renameat2, HERE, a, HERE, b, 0, 0); break;
    case SYS_renameat: answer = call(SYS_renameat2, a, b, c, d, 0, 0); break;
    case SYS_mkdir: answer = call(SYS_mkdirat, HERE, a, b, 0, 0, 0); break;
    case SYS_rmdir: answer = call(SYS_unlinkat, HERE, a, FOLDER, 0, 0, 0); break;
    case SYS_unlink: answer = call(SYS_unlinkat, HERE, a, 0, 0, 0, 0); break;
    case SYS_link: answer = call(SYS_linkat, HERE, a, HERE, b, 0, 0); break;
    case SYS_symlink: answer = call(SYS_symlinkat, a, HERE, b, 0, 0, 0); break;
    case SYS_readlink: answer = call(SYS_readlinkat, HERE, a, b, c, 0, 0); break;
    case SYS_chmod: answer = call(SYS_fchmodat, HERE, a, b, 0, 0, 0); break;
    case SYS_pipe: answer = call(SYS_pipe2, a, 0, 0, 0, 0, 0); break;
    case SYS_eventfd: answer = call(SYS_eventfd2, a, 0, 0, 0, 0, 0); break;
    case SYS_dup2: answer = a == b ? a : call(SYS_dup3, a, b, 0, 0, 0, 0); break;
    default: break;
    }
    all[REG_RAX] = answer;
}

__asm__(
    ".text\n"
    ".globl phone_start\n"
    ".type phone_start,@function\n"
    "phone_start:\n"
    "  sub $32, %rsp\n"                 /* the kernel's struct sigaction */
    "  lea phone_not_allowed(%rip), %rax\n"
    "  mov %rax, 0(%rsp)\n"
    "  movq $0x44000004, 8(%rsp)\n"     /* SA_NODEFER | SA_RESTORER | SA_SIGINFO */
    "  lea back(%rip), %rax\n"
    "  mov %rax, 16(%rsp)\n"
    "  movq $0, 24(%rsp)\n"
    "  mov %rdx, %r12\n"                /* what the kernel left for the usual entry */
    "  mov $13, %eax\n"                 /* rt_sigaction */
    "  mov $31, %edi\n"                 /* SIGSYS */
    "  mov %rsp, %rsi\n"
    "  xor %edx, %edx\n"
    "  mov $8, %r10d\n"
    "  syscall\n"
    "  mov %r12, %rdx\n"
    "  add $32, %rsp\n"
    "  xor %ebp, %ebp\n"
    "  jmp _start\n"
    "back:\n"
    "  mov $15, %eax\n"                 /* rt_sigreturn */
    "  syscall\n");

/*
 * Threads are begun with every signal held back, and a new one makes a call that is not allowed
 * (set_robust_list) before it lets them through: held back, the signal ends the program without
 * the handler being asked. This is called right before a thread is begun, so the signal is let
 * through here, and the new thread has that from this one. That this way of beginning a thread is
 * not known sends the library on to `clone`, which is allowed.
 */
int __wrap___clone3(void *arguments, unsigned long size, int (*function)(void *), void *argument) {
    unsigned long it = 1ul << (SIGSYS - 1);
    (void)arguments, (void)size, (void)function, (void)argument;
    call(SYS_rt_sigprocmask, SIG_UNBLOCK, (long)&it, 0, sizeof it, 0, 0);
    errno = ENOSYS;
    return -1;
}
