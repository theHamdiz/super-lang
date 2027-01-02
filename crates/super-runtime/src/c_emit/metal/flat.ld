/* Memory of a machine that loads a program and starts it: code, data, stack, heap.
 *
 * `super build` takes other sizes, as in `-Wl,--defsym=super_ram_size=1024M`, and writes them
 * above this. */
ENTRY(_start)
PROVIDE(super_ram_size = 128M);
PROVIDE(super_stack_size = 1M);
PHDRS
{
  code PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
  note PT_NOTE FLAGS(4);
}
SECTIONS
{
  . = @BASE@;
  .text : { KEEP(*(.super.start)) *(.text .text.*) } :code
  .note.Xen : { KEEP(*(.note.Xen)) } :code :note
  .rodata : { *(.rodata .rodata.* .srodata .srodata.*) } :code
  . = ALIGN(4096);
  .data : { *(.data .data.* .sdata .sdata.* .got .got.*) } :data
  .bss (NOLOAD) : ALIGN(4096)
  {
    super_bss_start = .;
    *(.bss .bss.* .sbss .sbss.* COMMON)
    . = ALIGN(16);
    super_bss_end = .;
  } :data
  /* Below the stack, memory that the program has no right to. */
  . = ALIGN(64K);
  super_guard_start = .;
  . = . + 64K;
  super_guard_end = .;
  . = ALIGN(. + super_stack_size, 16);
  super_stack_end = .;
  super_heap_start = .;
  super_heap_end = @RAM@ + super_ram_size;
  /DISCARD/ : { *(.eh_frame .eh_frame_hdr .ARM.exidx* .ARM.extab* .comment .note.GNU-stack .note.gnu.*) }
}
ASSERT(super_heap_start < super_heap_end, "the program does not fit in super_ram_size")
