/* Memory of a microcontroller: code and the first values of the data in flash, the rest in RAM.
 *
 * `super build` takes other places and sizes, as in `-Wl,--defsym=super_ram_size=128K`, and
 * writes them above this. */
ENTRY(_start)
PROVIDE(super_flash_start = 0);
PROVIDE(super_flash_size = 4M);
PROVIDE(super_ram_start = 0x20000000);
PROVIDE(super_ram_size = 4M);
PROVIDE(super_stack_size = 64K);
SECTIONS
{
  . = super_flash_start;
  .text : { KEEP(*(.super.start)) *(.text .text.*) *(.rodata .rodata.*) . = ALIGN(8); }
  super_data_from = .;
  . = super_ram_start;
  .data : AT(super_data_from)
  {
    super_data_start = .;
    *(.data .data.*)
    . = ALIGN(8);
    super_data_end = .;
  }
  .bss (NOLOAD) :
  {
    super_bss_start = .;
    *(.bss .bss.* COMMON)
    . = ALIGN(8);
    super_bss_end = .;
  }
  /* Below the stack, memory that the program has no right to. */
  . = ALIGN(4K);
  super_guard_start = .;
  . = . + 4K;
  super_guard_end = .;
  . = ALIGN(. + super_stack_size, 16);
  super_stack_end = .;
  super_heap_start = .;
  super_heap_end = super_ram_start + super_ram_size;
  /DISCARD/ : { *(.eh_frame .eh_frame_hdr .ARM.exidx* .ARM.extab* .comment .note.GNU-stack .note.gnu.*) }
}
ASSERT(super_heap_start < super_heap_end, "the program does not fit in super_ram_size")
ASSERT(super_data_from + (super_data_end - super_data_start) <= super_flash_start + super_flash_size, "the program does not fit in super_flash_size")
