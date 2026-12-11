1. Tầng OS & Kernel (Đụng thẳng Syscall & unsafe)
Mini Shell (rsh): Tự viết một terminal shell hỗ trợ pipe (ls | grep | wc), redirect (>, <), chạy nền (&), và quản lý job (fg/bg).

Khai thác: nix crate, fork/exec, file descriptors, signal handling (SIGINT, SIGCHLD).

Mini Container Runtime (mini docker): Tự tạo môi trường cô lập tiến trình bằng Linux Namespaces (PID, NET, MNT), pivot_root, và giới hạn CPU/RAM bằng cgroups.

Khai thác: Linux syscalls, hiểu bản chất container thực sự chạy thế nào dưới OS.

eBPF Network/Syscall Monitor: Viết chương trình chạy thẳng trong nhân Linux để đếm syscall của một process hoặc chặn gói tin mạng trước khi lên user-space.

Khai thác: aya (pure Rust eBPF), không cần viết C.

Custom Memory Allocator: Tự viết lại bộ cấp phát bộ nhớ (Bump hoặc Free-List Allocator) thay cho allocator mặc định của Rust.

Khai thác: GlobalAlloc trait, raw pointers (*mut u8), unsafe Rust chuẩn chỉnh.

2. Tầng Networking & Raw Protocols (Zero-Copy & C10K)
Mini Redis: In-memory Key-Value store hỗ trợ GET, SET, EXPIRE, PUB/SUB và lưu log xuống đĩa (AOF).

Khai thác: tokio, tự parse giao thức RESP bằng bytes::BytesMut, sharded Mutex hoặc DashMap.

Packet Sniffer (mini Wireshark): Bắt raw packet trực tiếp từ card mạng, bóc tách từng bit của header Ethernet → IPv4 → TCP/UDP.

Khai thác: pnet / pcap, bitwise operations, zero-copy parsing.

P2P File Transfer siêu tốc: Truyền file trực tiếp giữa 2 máy, tự động chia chunk, kiểm tra toàn vẹn dữ liệu và resume khi rớt mạng.

Khai thác: quinn (giao thức QUIC/HTTP3 trên nền UDP), blake3 (hash cực nhanh).

HTTP/1.1 & WebSocket Server from Scratch: Không dùng framework (axum/actix), tự đọc raw TcpStream, parse HTTP header và thực hiện WebSocket handshake bằng tay.

Khai thác: Hiểu sâu state machine, framing, và quản lý buffer.

3. Tầng Threading, Channels & Lock-Free (Vắt kiệt CPU)
Custom Work-Stealing Thread Pool (mini rayon): Tự xây dựng bộ chia việc đa luồng nơi các thread rảnh tự đi "trộm" task từ hàng đợi của thread bận.

Khai thác: std::thread, crossbeam-deque, Condvar, Arc.

Lock-Free Ring Buffer / Event Bus: Xây dựng hệ thống truyền tin nội bộ (kiểu LMAX Disruptor) chịu tải hàng triệu event/giây mà không dùng bất kỳ Mutex nào.

Khai thác: std::sync::atomic (Acquire/Release/SeqCst), UnsafeCell, CachePadded (tránh false sharing giữa các nhân CPU).

Distributed Task Queue: Một hệ thống điều phối job (giống Celery/Sidekiq) có worker pool, backpressure (chống tràn RAM khi task vào quá nhanh), retry và dead-letter queue.

Khai thác: Bounded channels, tokio::sync::Semaphore, select!.

4. Tầng Automation & DevOps Tools (Nhẹ, nhanh, 1 file binary)
OS-Level Macro & GUI Automator: Chạy ngầm dưới 5MB RAM, bắt phím tắt toàn cục (global hotkey), tự động điều khiển chuột/phím, đọc/ghi clipboard và kích hoạt chuỗi thao tác theo kịch bản.

Khai thác: rdev, enigo, arboard, tích hợp Windows API / X11-Wayland.

High-Speed Headless Scraper & Web Automator: Điều khiển trình duyệt qua Chrome DevTools Protocol (CDP) kết hợp pool request song song, tự xoay proxy và giới hạn tốc độ.

Khai thác: chromiumoxide, reqwest, tokio.

Real-Time File Sync (mini rsync): Theo dõi thư mục thời gian thực, dùng thuật toán rolling hash để chỉ gửi đúng phần byte bị thay đổi qua mạng.

Khai thác: notify, zstd (nén real-time), differential sync.

5. Tầng Mở rộng: FFI & no_std (Vượt biên giới)
Rust-Powered Python Native Extension: Viết lõi xử lý nặng (parse log, tính toán, networking) bằng Rust rồi đóng gói thành thư viện .so/.pyd cho Python import trực tiếp—tăng tốc gấp 20–100 lần.

Khai thác: pyo3, maturin, giải phóng GIL (py.allow_threads) để chạy đa luồng thật trong Python.

Bare-Metal Async Firmware (no_std): Viết firmware chạy trực tiếp trên vi điều khiển (ESP32 hoặc STM32) không cần hệ điều hành, nhưng vẫn dùng được async/await để đọc cảm biến và gửi mạng song song.

Khai thác: embassy framework, no_std, zero-cost abstraction trên thanh ghi phần cứng.