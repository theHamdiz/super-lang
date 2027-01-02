/* How a program starts on a processor without a system, and the machine that it finds there.
 *
 * Without a word from the program, that is the `virt` machine of QEMU for ARM and RISC-V, an MPS2
 * board for Cortex-M, and a PC with a serial port for x86-64. Everything here is weak: a board
 * brings its own `_start`, `super_bare_write`, `super_bare_now` or `super_bare_exit` by linking a
 * file that has them, and its own linker script in place of the one of the compiler.
 */
#if defined(SUPER_METAL)
#define SUP_WEAK __attribute__((weak, used))
#define SUP_AT(type, address) (*(volatile type *)(uintptr_t)(address))

int main(int argc, char **argv);
static void sup_board_begin(void);

__attribute__((used)) _Noreturn void super_board_main(void) {
  char *none[] = { NULL };
  sup_board_begin();
  exit(main(0, none));
}

/* No memory: the program has no right to it. The stack grows down to there. */
extern char super_guard_start[], super_guard_end[], super_stack_end[];
/* Faults have a stack of their own, as the one of the program may be full. */
__attribute__((used, aligned(16))) char sup_fault_stack[8192];

/* The processor stopped the program: the stack is full, or an instruction or an address does not
   exist. */
/* Where nobody listens, the instruction that tells a debugger the status is a fault of its own. */
static bool sup_ending;
__attribute__((used)) _Noreturn void super_board_fault(uintptr_t why, uintptr_t at, uintptr_t address) {
  static bool again;
  if (!again && !sup_ending) {
    again = true;
    if (address >= (uintptr_t)super_guard_start && address < (uintptr_t)super_guard_end) {
      (void)fputs("error: panic: stack overflow\n", stderr);
      super_bare_exit(1);
    }
    (void)fprintf(stderr, "error: panic: processor fault %llu at %p, address %p\n", (unsigned long long)why, (void *)at, (void *)address);
  }
  super_bare_exit(134);
  for (;;) {}
}

#if defined(__x86_64__)
/* ------------------------------------------------------------------------------------ x86-64 --- */
/* GRUB finds the program by the first header, and QEMU by the note. Both start it with 32 bits. */
__asm__(
  ".pushsection .super.start, \"ax\", @progbits\n"
  ".balign 8\n"
  "1: .long 0xe85250d6, 0, 2f - 1b, -(0xe85250d6 + (2f - 1b))\n"
  "   .word 0, 0\n .long 8\n"
  "2:\n"
  ".code32\n"
  ".weak _start\n .type _start, @function\n"
  "_start:\n"
  "  cli\n  cld\n"
  "  movl $super_stack_end, %esp\n"
  "  movl $super_bss_start, %edi\n  movl $super_bss_end, %ecx\n"
  "  subl %edi, %ecx\n  shrl $2, %ecx\n  xorl %eax, %eax\n  rep stosl\n"
  /* The first 4 GiB, every address at itself, in pages of 2 MiB. */
  "  movl $sup_pages + 0x1003, sup_pages\n"
  "  movl $sup_pages + 0x2003, %eax\n  movl $sup_pages + 0x1000, %edi\n  movl $4, %ecx\n"
  "3: movl %eax, (%edi)\n  addl $0x1000, %eax\n  addl $8, %edi\n  loop 3b\n"
  "  movl $0x83, %eax\n  movl $sup_pages + 0x2000, %edi\n  movl $2048, %ecx\n"
  "4: movl %eax, (%edi)\n  addl $0x200000, %eax\n  addl $8, %edi\n  loop 4b\n"
  "  movl $sup_pages, %eax\n  movl %eax, %cr3\n"
  /* Long addresses, and the registers for floating-point numbers. */
  "  movl %cr4, %eax\n  orl $0x620, %eax\n  movl %eax, %cr4\n"
  "  movl $0xc0000080, %ecx\n  rdmsr\n  orl $0x100, %eax\n  wrmsr\n"
  "  movl %cr0, %eax\n  andl $~4, %eax\n  orl $0x80000003, %eax\n  movl %eax, %cr0\n"
  "  lgdt sup_gdt_at\n"
  "  ljmp $8, $5f\n"
  ".code64\n"
  "5: movw $16, %ax\n  movw %ax, %ds\n  movw %ax, %es\n  movw %ax, %ss\n"
  "  xorl %eax, %eax\n  movw %ax, %fs\n  movw %ax, %gs\n  xorl %ebp, %ebp\n"
  "  movl $super_stack_end, %esp\n"
  "  call super_board_main\n"
  ".balign 8\n"
  "sup_gdt: .quad 0, 0x00af9a000000ffff, 0x00cf92000000ffff, 0, 0\n"
  "sup_gdt_at: .word 39\n .quad sup_gdt\n"
  /* One entry for each fault: some leave a number on the stack, the others get one. */
  ".balign 16\n"
  "sup_faults:\n"
  ".set sup_n, 0\n"
  ".rept 32\n"
  "  .balign 16\n"
  "  .if ((0x60227d00 >> sup_n) & 1) == 0\n  pushq $0\n  .endif\n"
  "  pushq $sup_n\n"
  "  jmp 6f\n"
  "  .set sup_n, sup_n + 1\n"
  ".endr\n"
  "6: movq (%rsp), %rdi\n  movq 16(%rsp), %rsi\n  movq %cr2, %rdx\n"
  "  andq $-16, %rsp\n  call super_board_fault\n"
  ".popsection\n"
  ".pushsection .note.Xen, \"a\", @note\n"
  ".balign 4\n .long 4, 4, 18\n .asciz \"Xen\"\n .long _start\n"
  ".popsection\n"
  ".pushsection .bss.sup_pages, \"aw\", @nobits\n"
  ".balign 4096\n sup_pages: .skip 6 * 4096\n"
  ".popsection\n");

static inline void sup_port(uint16_t port, uint8_t v) { __asm__ volatile("outb %0, %1" : : "a"(v), "Nd"(port)); }
static inline uint8_t sup_from_port(uint16_t port) {
  uint8_t v;
  __asm__ volatile("inb %1, %0" : "=a"(v) : "Nd"(port));
  return v;
}
static inline uint64_t sup_ticks(void) {
  uint32_t low, high;
  __asm__ volatile("lfence\n rdtsc" : "=a"(low), "=d"(high));
  return (uint64_t)high << 32 | low;
}
static double sup_tick_ns;
extern char sup_faults[];
extern uint64_t sup_gdt[], sup_pages[];
static void sup_board_begin(void) {
  /* The 2 MiB around the guard in pages of 4 KiB, without those of the guard. */
  static uint64_t small[512] __attribute__((aligned(4096)));
  uintptr_t guard = (uintptr_t)super_guard_start, first = guard >> 21 << 21;
  for (uintptr_t i = 0; i < 512; i++) {
    uintptr_t page = first + i * 4096;
    small[i] = page >= guard && page < (uintptr_t)super_guard_end ? 0 : page | 3;
  }
  sup_pages[1024 + (guard >> 21)] = (uintptr_t)small | 3;
  __asm__ volatile("movq %0, %%cr3" : : "r"(sup_pages) : "memory");
  /* The stack for faults. */
  static uint32_t task[26];
  uint64_t stack = (uintptr_t)(sup_fault_stack + sizeof sup_fault_stack), here = (uintptr_t)task;
  task[9] = (uint32_t)stack, task[10] = (uint32_t)(stack >> 32);
  sup_gdt[3] = (sizeof task - 1) | (here & 0xffffff) << 16 | 0x89ull << 40 | (here >> 24 & 0xff) << 56;
  sup_gdt[4] = here >> 32;
  __asm__ volatile("ltr %w0" : : "r"(24));
  static uint64_t table[32][2];
  for (int i = 0; i < 32; i++) {
    uint64_t to = (uintptr_t)sup_faults + (uintptr_t)i * 16;
    table[i][0] = (to & 0xffff) | 8 << 16 | 0x8e01ull << 32 | (to >> 16 & 0xffff) << 48;
    table[i][1] = to >> 32;
  }
  struct __attribute__((packed)) { uint16_t size; uint64_t at; } where = { sizeof table - 1, (uintptr_t)table };
  __asm__ volatile("lidt %0" : : "m"(where));
  /* The first serial port: 115200 bits per second, 8 data bits, one stop bit. */
  static const uint8_t set[][2] = { { 1, 0 }, { 3, 0x80 }, { 0, 1 }, { 1, 0 }, { 3, 3 }, { 2, 7 }, { 4, 3 } };
  for (size_t i = 0; i < sizeof set / sizeof set[0]; i++) sup_port(0x3f8 + set[i][0], set[i][1]);
  /* How fast the counter of the processor is: 10 ms by the timer that every PC has. */
  sup_port(0x61, (uint8_t)((sup_from_port(0x61) & ~2) | 1));
  sup_port(0x43, 0xb0);
  sup_port(0x42, 11932 & 0xff);
  sup_port(0x42, 11932 >> 8);
  uint64_t from = sup_ticks();
  while (!(sup_from_port(0x61) & 0x20)) {}
  sup_tick_ns = 11932.0 / 1193181.8 * 1e9 / (double)(sup_ticks() - from);
}
SUP_WEAK void super_bare_write(int32_t fd, const void *bytes, size_t len) {
  (void)fd;
  for (const uint8_t *p = bytes; len; len--, p++) {
    while (!(sup_from_port(0x3fd) & 0x20)) {}
    sup_port(0x3f8, *p);
  }
}
static double sup_steady(void) { return (double)sup_ticks() * sup_tick_ns; }
static int sup_cmos(int at) {
  sup_port(0x70, (uint8_t)at);
  return sup_from_port(0x71);
}
/* The clock with a battery has the date in parts, mostly with two decimal digits in a byte. */
static double sup_since_1970(void) {
  int now[6], before[6];
  static const int at[6] = { 0, 2, 4, 7, 8, 9 };
  do {
    while (sup_cmos(10) & 0x80) {}
    for (int i = 0; i < 6; i++) before[i] = sup_cmos(at[i]);
    while (sup_cmos(10) & 0x80) {}
    for (int i = 0; i < 6; i++) now[i] = sup_cmos(at[i]);
  } while (memcmp(now, before, sizeof now) != 0);
  int how = sup_cmos(11);
  bool evening = !(how & 2) && (now[2] & 0x80);
  now[2] &= 0x7f;
  if (!(how & 4)) for (int i = 0; i < 6; i++) now[i] = now[i] / 16 * 10 + now[i] % 16;
  if (!(how & 2)) now[2] = now[2] % 12 + (evening ? 12 : 0);
  int64_t y = 2000 + now[5] - (now[4] <= 2), m = (now[4] + 9) % 12;
  int64_t days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + now[3] - 1 - 719468;
  return (double)(((days * 24 + now[2]) * 60 + now[1]) * 60 + now[0]) * 1e9;
}
SUP_WEAK void super_bare_exit(int32_t code) {
  /* QEMU with `-device isa-debug-exit,iobase=0xf4` ends with status 2 * code + 1. */
  if (code) __asm__ volatile("outl %0, %1" : : "a"(code), "Nd"((uint16_t)0xf4));
  /* And this turns it off. */
  __asm__ volatile("outw %0, %1" : : "a"((uint16_t)0x2000), "Nd"((uint16_t)0x604));
  for (;;) __asm__ volatile("cli\n hlt");
}

#elif defined(__aarch64__)
/* ------------------------------------------------------------------------------------- ARM64 --- */
__asm__(
  ".pushsection .super.start, \"ax\", %progbits\n"
  ".weak _start\n .type _start, %function\n"
  "_start:\n"
  /* One processor works, the others sleep. */
  "  mrs x0, mpidr_el1\n  and x0, x0, #0xff\n"
  "1: cbz x0, 2f\n  wfe\n  b 1b\n"
  "2: mrs x0, CurrentEL\n  cmp x0, #8\n  b.ne 3f\n"
  /* Started as a hypervisor: go on as a system. */
  "  mov x0, #0x80000000\n  msr hcr_el2, x0\n"
  "  mov x0, #0x33ff\n  msr cptr_el2, x0\n"
  "  mov x0, #3\n  msr cnthctl_el2, x0\n  msr cntvoff_el2, xzr\n"
  "  mov x0, #0x3c5\n  msr spsr_el2, x0\n"
  "  adr x0, 3f\n  msr elr_el2, x0\n  eret\n"
  "3: mov x0, #0x300000\n  msr cpacr_el1, x0\n  isb\n"
  "  ldr x0, =sup_fault_stack + 8192\n  mov sp, x0\n"
  "  msr spsel, #0\n  ldr x0, =super_stack_end\n  mov sp, x0\n"
  "  ldr x0, =sup_faults\n  msr vbar_el1, x0\n"
  "  ldr x0, =super_bss_start\n  ldr x1, =super_bss_end\n"
  "4: cmp x0, x1\n  b.hs 5f\n  stp xzr, xzr, [x0], #16\n  b 4b\n"
  "5: mov x29, xzr\n  bl super_board_main\n"
  ".ltorg\n"
  ".balign 2048\n"
  "sup_faults:\n"
  ".rept 16\n  .balign 128\n  b 6f\n .endr\n"
  "6: mrs x0, esr_el1\n  mrs x1, elr_el1\n  mrs x2, far_el1\n  b super_board_fault\n"
  ".popsection\n");

static void sup_board_begin(void) {
  /* Every address at itself. The first GiB has the devices, and memory follows. Without this map
     all memory counts as a device, which allows no address that is not a multiple of the size. */
  static uint64_t map[512] __attribute__((aligned(4096))), large[512] __attribute__((aligned(4096)));
  static uint64_t small[512] __attribute__((aligned(4096)));
  map[0] = 0x0060000000000401;
  for (uint64_t i = 1; i < 512; i++) map[i] = i << 30 | 0x705;
  /* The guard is left out, so what is around it needs smaller pages. */
  uint64_t guard = (uintptr_t)super_guard_start, first = guard >> 21 << 21;
  for (uint64_t i = 0; i < 512; i++) {
    uint64_t page = first + i * 4096;
    large[i] = (guard >> 30 << 30) + (i << 21) | 0x705;
    small[i] = page >= guard && page < (uintptr_t)super_guard_end ? 0 : page | 0x707;
  }
  large[guard >> 21 & 511] = (uintptr_t)small | 3;
  map[guard >> 30] = (uintptr_t)large | 3;
  uint64_t control;
  __asm__ volatile(
    "msr mair_el1, %1\n msr tcr_el1, %2\n msr ttbr0_el1, %3\n dsb sy\n tlbi vmalle1\n dsb sy\n isb\n"
    "mrs %0, sctlr_el1\n orr %0, %0, #1\n orr %0, %0, #4\n orr %0, %0, #0x1000\n bic %0, %0, #2\n"
    "msr sctlr_el1, %0\n isb"
    : "=&r"(control) : "r"(0xff00ull), "r"(0x200803519ull), "r"(map) : "memory");
}
SUP_WEAK void super_bare_write(int32_t fd, const void *bytes, size_t len) {
  (void)fd;
  for (const uint8_t *p = bytes; len; len--, p++) {
    while (SUP_AT(uint32_t, 0x09000018) & 0x20) {}
    SUP_AT(uint32_t, 0x09000000) = *p;
  }
}
static double sup_steady(void) {
  uint64_t n, hz;
  __asm__ volatile("isb\n mrs %0, cntvct_el0\n mrs %1, cntfrq_el0" : "=r"(n), "=r"(hz));
  return (double)n * (1e9 / (double)hz);
}
static double sup_since_1970(void) { return (double)SUP_AT(uint32_t, 0x09010000) * 1e9; }
SUP_WEAK void super_bare_exit(int32_t code) {
  if (!sup_ending) {
    /* With `-semihosting`, QEMU ends with this status. Without it, this is a fault, which leads
       here a second time. */
    sup_ending = true;
    uint64_t said[2] = { 0x20026, (uint64_t)code };
    register uint64_t what __asm__("x0") = 0x18;
    register uint64_t *with __asm__("x1") = said;
    __asm__ volatile("hlt #0xf000" : "+r"(what) : "r"(with) : "memory");
  }
  /* And this turns the machine off. */
  register uint64_t off __asm__("x0") = 0x84000008;
  __asm__ volatile("hvc #0" : "+r"(off) : : "x1", "x2", "x3", "memory");
  for (;;) __asm__ volatile("wfi");
}

#elif defined(__riscv)
/* ------------------------------------------------------------------------------------ RISC-V --- */
#if __riscv_xlen == 64
#define SUP_CLEAR "sd zero, 0(t0)\n  addi t0, t0, 8\n"
#else
#define SUP_CLEAR "sw zero, 0(t0)\n  addi t0, t0, 4\n"
#endif
__asm__(
  ".pushsection .super.start, \"ax\", %progbits\n"
  ".option push\n .option norelax\n .option arch, +zicsr\n"
  ".weak _start\n .type _start, %function\n"
  "_start:\n"
  "  csrr t0, mhartid\n"
  "1: beqz t0, 2f\n  wfi\n  j 1b\n"
  "2: la sp, super_stack_end\n"
  "  la t0, sup_faults\n  csrw mtvec, t0\n"
#if defined(__riscv_flen)
  "  li t0, 0x2000\n  csrs mstatus, t0\n  csrw fcsr, zero\n"
#endif
  "  la t0, super_bss_start\n  la t1, super_bss_end\n"
  "3: bgeu t0, t1, 4f\n  " SUP_CLEAR "  j 3b\n"
  /* No one may touch the guard: 64 KiB, as `(start | 32 KiB - 1) / 4`, locked. */
  "4: la t0, super_guard_start\n  li t1, 0x7fff\n  or t0, t0, t1\n  srli t0, t0, 2\n"
  "  csrw pmpaddr0, t0\n  li t0, 0x98\n  csrw pmpcfg0, t0\n"
  "  li s0, 0\n  call super_board_main\n"
  ".balign 4\n"
  "sup_faults:\n"
  "  la sp, sup_fault_stack + 8192\n"
  "  csrr a0, mcause\n  csrr a1, mepc\n  csrr a2, mtval\n  tail super_board_fault\n"
  ".option pop\n"
  ".popsection\n");

static void sup_board_begin(void) {}
SUP_WEAK void super_bare_write(int32_t fd, const void *bytes, size_t len) {
  (void)fd;
  for (const uint8_t *p = bytes; len; len--, p++) {
    while (!(SUP_AT(uint8_t, 0x10000005) & 0x20)) {}
    SUP_AT(uint8_t, 0x10000000) = *p;
  }
}
/* A count of 10 MHz, in two halves. */
static double sup_steady(void) {
  uint32_t low, high;
  do {
    high = SUP_AT(uint32_t, 0x0200bffc);
    low = SUP_AT(uint32_t, 0x0200bff8);
  } while (high != SUP_AT(uint32_t, 0x0200bffc));
  return (double)((uint64_t)high << 32 | low) * 100.0;
}
static double sup_since_1970(void) {
  uint32_t low = SUP_AT(uint32_t, 0x00101000);
  return (double)((uint64_t)SUP_AT(uint32_t, 0x00101004) << 32 | low);
}
SUP_WEAK void super_bare_exit(int32_t code) {
  SUP_AT(uint32_t, 0x00100000) = code ? (uint32_t)code << 16 | 0x3333 : 0x5555;
  for (;;) __asm__ volatile("wfi");
}

#elif defined(__arm__) && defined(__ARM_ARCH_PROFILE) && __ARM_ARCH_PROFILE == 'M'
/* ---------------------------------------------------------------------------------- Cortex-M --- */
extern char super_data_start[], super_data_end[], super_data_from[];
extern char super_bss_start[], super_bss_end[];
static volatile uint64_t sup_milliseconds;
static void sup_every_millisecond(void) { sup_milliseconds++; }
static void sup_stopped(void) {
  uint32_t why = SUP_AT(uint32_t, 0xe000ed28), stack, address, at = 0;
  __asm__ volatile("mrs %0, psp" : "=r"(stack));
  address = why & 0x80 ? SUP_AT(uint32_t, 0xe000ed34) : why & 0x8000 ? SUP_AT(uint32_t, 0xe000ed38) : stack;
  /* The processor left the place of the instruction on the stack, unless that is full. */
  if (stack >= (uintptr_t)super_guard_end && stack < (uintptr_t)super_stack_end) at = ((uint32_t *)stack)[6];
  super_board_fault(why, at, address);
}
SUP_WEAK void _start(void) {
#if defined(__ARM_FP)
  SUP_AT(uint32_t, 0xe000ed88) |= 0xf << 20;
  __asm__ volatile("dsb\n isb");
#endif
  for (uint32_t *to = (uint32_t *)super_data_start, *from = (uint32_t *)super_data_from; to < (uint32_t *)super_data_end;) *to++ = *from++;
  for (uint32_t *to = (uint32_t *)super_bss_start; to < (uint32_t *)super_bss_end;) *to++ = 0;
  /* The guard: 4 KiB that no one may touch. Everything else stays as it is. */
  SUP_AT(uint32_t, 0xe000ed98) = 0;
  SUP_AT(uint32_t, 0xe000ed9c) = (uintptr_t)super_guard_start;
  SUP_AT(uint32_t, 0xe000eda0) = 1 << 28 | 11 << 1 | 1;
  SUP_AT(uint32_t, 0xe000ed94) = 5;
  /* Until here on the stack for faults. */
  __asm__ volatile("msr psp, %0\n msr control, %1\n dsb\n isb\n bl super_board_main" : : "r"(super_stack_end), "r"(2));
  __builtin_unreachable();
}
/* The processor reads its first stack and its first instruction from here. */
__attribute__((section(".super.start"), used)) static void (*const sup_vectors[16])(void) = {
  (void (*)(void))(sup_fault_stack + sizeof sup_fault_stack), _start, sup_stopped, sup_stopped, sup_stopped, sup_stopped,
  sup_stopped,                     sup_stopped, sup_stopped, sup_stopped, sup_stopped, sup_stopped,
  sup_stopped,                     sup_stopped, sup_stopped, sup_every_millisecond,
};
enum { SUP_HZ = 25000000 };
static void sup_board_begin(void) {
  SUP_AT(uint32_t, 0xe000e014) = SUP_HZ / 1000 - 1;
  SUP_AT(uint32_t, 0xe000e018) = 0;
  SUP_AT(uint32_t, 0xe000e010) = 7;
  /* The first serial port of an MPS2 board. */
  SUP_AT(uint32_t, 0x40004010) = SUP_HZ / 115200;
  SUP_AT(uint32_t, 0x40004008) = 1;
}
SUP_WEAK void super_bare_write(int32_t fd, const void *bytes, size_t len) {
  (void)fd;
  for (const uint8_t *p = bytes; len; len--, p++) {
    while (SUP_AT(uint32_t, 0x40004004) & 1) {}
    SUP_AT(uint32_t, 0x40004000) = *p;
  }
}
static double sup_steady(void) {
  static double last;
  uint64_t ms;
  uint32_t left;
  bool due;
  /* Half of the number may be from before the interrupt: then the second look differs. The timer
   * may also have begun again while its interrupt still waits, which counts as taken here, or the
   * time would go back by a millisecond. */
  do {
    ms = sup_milliseconds;
    left = SUP_AT(uint32_t, 0xe000e018);
    due = SUP_AT(uint32_t, 0xe000ed04) >> 26 & 1;
    if (due) left = SUP_AT(uint32_t, 0xe000e018);
  } while (ms != sup_milliseconds);
  double t = (double)(ms + due) * 1e6 + (double)(SUP_HZ / 1000 - 1 - left) * (1e9 / SUP_HZ);
  /* Two interrupts that come as one, where the program was held up, lose a millisecond. */
  return last = t > last ? t : last;
}
/* These boards have no calendar: time begins when the program does. */
static double sup_since_1970(void) { return sup_steady(); }
SUP_WEAK void super_bare_exit(int32_t code) {
  /* A debugger, or QEMU with `-semihosting`, ends with this status. */
  uint32_t said[2] = { 0x20026, (uint32_t)code };
  if (!sup_ending) {
    sup_ending = true;
    register uint32_t what __asm__("r0") = 0x20;
    register uint32_t *with __asm__("r1") = said;
    __asm__ volatile("bkpt 0xab" : "+r"(what) : "r"(with) : "memory");
  }
  for (;;) __asm__ volatile("wfi");
}

#else
#error "Super does not know how a program starts on this processor"
#endif

SUP_WEAK double super_bare_now(int32_t clock) {
  static double begin;
  double t = sup_steady();
  if (clock != CLOCK_REALTIME) return t;
  if (begin == 0.0) begin = sup_since_1970() - t;
  return begin + t;
}
#endif
