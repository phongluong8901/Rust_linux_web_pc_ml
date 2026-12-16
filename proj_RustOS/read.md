Lộ trình nhánh Rust Operating System (OSDev) gồm 12 nhóm (36 dự án) đi từ môi trường no_std khởi động trên QEMU, quản lý bộ nhớ, đa nhiệm, Userspace/Syscall, driver phần cứng, mạng, đồ họa cho tới Hypervisor và RTOS trên ARM/RISC-V.

- Nhóm 1: Khởi động & Môi trường no_std (Bare-metal & Booting)
Làm quen với việc lập trình không có hệ điều hành, không có thư viện chuẩn std, chạy trực tiếp trên phần cứng/QEMU.
bare-metal-hello (bootloader + x86_64): Tạo kernel tối thiểu no_std, thiết lập panic handler và in chữ ra bộ đệm VGA Text Mode hoặc cổng Serial (COM1) trên QEMU.
uefi-boot-app (uefi): Viết ứng dụng UEFI thuần Rust chạy ngay khi bật máy: đọc bản đồ bộ nhớ (Memory Map), lấy độ phân giải màn hình GOP và nạp file kernel.
multiboot2-entry (multiboot2 + core::arch::global_asm!): Tự viết đoạn Assembly khởi động chuyển CPU từ 32-bit Protected Mode lên 64-bit Long Mode rồi nhảy vào hàm kernel_main bằng Rust.

- Nhóm 2: Ngắt, Ngoại lệ & Phần cứng Cơ bản (Interrupts & Timers)
Giúp kernel phản hồi các sự kiện phần cứng và không bị sập khi gặp lỗi CPU.
idt-exception-handler (x86_64): Dựng bảng mô tả ngắt (IDT) và TSS (Task State Segment) để bắt các ngoại lệ CPU như Breakpoint, Page Fault và Double Fault trên ngăn xếp riêng.
pic-apic-timer (x86_64 + pic8259): Cấu hình bộ điều khiển ngắt PIC/APIC và bộ định thời PIT/LAPIC Timer để tạo nhịp tick hệ thống chính xác.
ps2-keyboard-shell (pc-keyboard + spin): Bắt ngắt bàn phím PS/2 (IRQ1), giải mã scancode thành ký tự và dựng giao diện dòng lệnh mini chạy ngay trong kernel.

- Nhóm 3: Quản lý Bộ nhớ (Memory Management & Allocators)
Nền tảng cốt lõi để cấp phát RAM động và cô lập vùng nhớ giữa các tiến trình.
frame-allocator-buddy (no_std): Hiện thực trình cấp phát khung trang vật lý (Bitmap và Buddy Allocator) quản lý các vùng RAM khả dụng từ Memory Map.
paging-virtual-mem (x86_64): Quản lý bảng trang 4 cấp (PML4), ánh xạ địa chỉ ảo ↔ vật lý và thiết lập quyền bảo vệ trang (Read/Write/No-Execute).
kernel-heap-allocator (core::alloc::GlobalAlloc): Tự cài đặt Bump, Linked-List hoặc Slab Allocator cho kernel Heap để mở khóa crate alloc (Vec, Box, String, BTreeMap).

- Nhóm 4: Đa nhiệm, Lập lịch & Đồng bộ (Multitasking & Sync)
Chạy đồng thời nhiều tác vụ mà không gây race condition hay deadlock trong kernel.
async-kernel-executor (core::future + crossbeam-queue): Xây dựng bộ thực thi bất đồng bộ (Cooperative Multitasking) dùng async/await để xử lý bàn phím, timer và I/O không chặn.
preemptive-scheduler (core::arch::asm!): Hiện thực bộ lập lịch chiếm quyền (Round-Robin / Priority): lưu và khôi phục toàn bộ thanh ghi CPU (Context Switch) mỗi khi ngắt Timer kích hoạt.
kernel-sync-primitives (core::sync::atomic): Tự viết Spinlock, IrqMutex (tự tắt ngắt khi giữ khóa để tránh deadlock), RwLock và WaitQueue.

- Nhóm 5: Không gian Người dùng & Lời gọi Hệ thống (Userspace & Syscalls)
Tách biệt hoàn toàn mã ứng dụng (Ring 3) khỏi mã lõi hệ điều hành (Ring 0).
elf-binary-loader (xmas-elf / goblin): Đọc file thực thi định dạng ELF64, cấp phát vùng nhớ ảo riêng và nạp các segment (PT_LOAD) vào đúng địa chỉ.
ring3-process-runner (x86_64): Chuyển CPU từ Ring 0 xuống Ring 3 bằng iretq / sysretq để thực thi chương trình người dùng một cách cô lập.
syscall-dispatcher (core::arch::asm! + MSR): Cài đặt cơ chế syscall/sysret theo phong cách POSIX (sys_read, sys_write, sys_exit, sys_brk, sys_spawn).

- Nhóm 6: Trình điều khiển Thiết bị & Bus (Device Drivers & PCIe)
Giao tiếp trực tiếp với phần cứng qua Port I/O, MMIO và DMA.
pci-bus-enumerator (x86_64): Quét toàn bộ thiết bị trên bus PCI/PCIe, đọc thanh ghi cấu hình và BAR (Base Address Register) để nhận diện ổ cứng, card mạng, GPU.
virtio-blk-driver (virtio-drivers / tự viết): Viết driver ổ đĩa ảo VirtIO-Block sử dụng Virtqueue (ring buffer + DMA) để đọc/ghi sector đĩa trên QEMU.
ahci-nvme-storage (no_std + MMIO): Điều khiển ổ cứng thực tế qua giao thức AHCI (SATA) hoặc NVMe (Submission/Completion Queue qua MMIO).

- Nhóm 7: Hệ thống Tệp & VFS (Filesystems & Storage)
Tổ chức dữ liệu thành cây thư mục và tệp tin thay vì đọc/ghi sector thô.
vfs-ramfs-layer (alloc): Xây dựng lớp Virtual File System (Inode, Dentry, File Descriptor Table) cùng hệ thống tệp lưu trên RAM (ramfs/tmpfs).
fat32-fs-driver (no_std + alloc): Hiện thực trình đọc/ghi phân vùng FAT32 (Boot Sector, bảng FAT, Cluster chain, tên file dài LFN) gắn trực tiếp lên VirtIO-Block.
mini-ext2-fs (no_std + alloc): Đọc/ghi hệ thống tệp ext2 (Superblock, Block Group Descriptor, Inode bitmap, Direct/Indirect blocks).

- Nhóm 8: Ngăn xếp Mạng trong Kernel (Kernel Networking)
Đưa hệ điều hành tự viết kết nối ra mạng LAN/Internet.
virtio-net-driver (no_std): Viết driver card mạng VirtIO-Net nhận và gửi khung Ethernet thô qua DMA ring buffer.
smoltcp-kernel-net (smoltcp + alloc): Tích hợp ngăn xếp TCP/IP smoltcp vào kernel để tự xin IP (DHCP), trả lời ping (ICMP) và mở socket TCP/UDP.
kernel-http-status (smoltcp): Dựng web server nhỏ chạy thẳng trong OS tự viết, phục vụ trang xem thông số RAM, uptime và danh sách tiến trình từ trình duyệt máy host.

- Nhóm 9: Đồ họa, Framebuffer & Giao diện (Graphics & Windowing)
Chuyển từ màn hình văn bản đen trắng sang giao diện đồ họa có chuột và cửa sổ.
framebuffer-console (embedded-graphics / bitmap font): Vẽ pixel trực tiếp lên Linear Framebuffer (UEFI GOP), hiển thị font chữ sắc nét, hỗ trợ cuộn màn hình và màu sắc.
ps2-mouse-cursor (x86_64): Viết driver chuột PS/2 (IRQ12), giải mã gói 3-byte di chuyển/click và vẽ con trỏ chuột mượt bằng kỹ thuật Double Buffering.
mini-window-compositor (alloc): Xây dựng trình quản lý cửa sổ đơn giản hỗ trợ kéo thả, xếp lớp Z-order, thanh tiêu đề và cửa sổ terminal đồ họa.

- Nhóm 10: Giao tiếp Liên tiến trình & Userland (IPC & Shell)
Hoàn thiện hệ sinh thái ứng dụng chạy trên hệ điều hành của riêng bạn.
ipc-pipes-shm (alloc): Cài đặt đường ống Pipe (|), hàng đợi tin nhắn (Message Queue) và vùng nhớ chia sẻ (Shared Memory) giữa các tiến trình Userspace.
mini-libc-rust (no_std): Viết thư viện chuẩn tối thiểu cho ứng dụng Userspace, bọc các lệnh syscall thô thành API Rust thân thiện (println!, open, read, exit).
ring3-user-shell (mini-libc-rust): Viết Shell chạy hoàn toàn ở Ring 3 hỗ trợ các lệnh cơ bản (ls, cat, ps, mkdir, echo), chuyển hướng file và pipe.

- Nhóm 11: Đa nhân, Ảo hóa & Hypervisor (SMP & Virtualization)
Khai thác nhiều nhân CPU song song và tự dựng môi trường chạy máy ảo.
acpi-smp-boot (acpi + x86_64): Phân tích bảng ACPI (MADT) và gửi chuỗi tín hiệu INIT–SIPI để đánh thức các nhân CPU phụ (Application Processors) chạy song song thực sự.
mini-vmm-kvm (kvm-ioctls + vm-memory): Viết Virtual Machine Monitor (VMM) trên Linux (mô hình Firecracker thu nhỏ) để khởi chạy một kernel khách qua KVM.
bare-metal-vmx-lab (x86_64): Thử nghiệm bật chế độ ảo hóa phần cứng Intel VT-x (VMX) trực tiếp từ kernel để tạo máy ảo mức thấp (Type-1 Hypervisor tối giản).

- Nhóm 12: Hệ điều hành Nhúng & Kiến trúc Khác (RISC-V, ARM & RTOS)
Mở rộng kỹ năng OS sang kiến trúc hiện đại và vi điều khiển thực tế.
riscv-qemu-os (riscv + no_std): Viết micro-OS cho kiến trúc RISC-V 64-bit trên QEMU (OpenSBI, Sv39 Paging, PLIC/CLINT) — kiến trúc tinh gọn, ít di sản cũ hơn x86_64.
aarch64-board-kernel (aarch64-cpu + no_std): Dựng kernel bare-metal 64-bit cho ARM (QEMU virt, Raspberry Pi hoặc Orange Pi) với UART, bộ ngắt GIC và MMU.
mini-rtos-cortex-m (cortex-m + no_std): Tự viết nhân RTOS với bộ lập lịch ưu tiên cứng (Preemptive Priority Scheduler) và hàng đợi tin nhắn chạy trên vi điều khiển ARM Cortex-M (STM32).
