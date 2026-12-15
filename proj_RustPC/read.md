Chuyển sang mảng RustPC (ứng dụng Desktop, tự động hóa PC và tương tác sâu với Windows/Linux) — đây là đất diễn cực mạnh của Rust vì file .exe nhỏ gọn, ăn rất ít RAM và không cần máy ảo hay Electron.

Dưới đây là 4 nhóm cùng các mini-project thực chiến để bạn chọn lộ trình:

- Nhóm 1: Giám sát Hệ thống & Quản lý Tiến trình (OS & TUI)
Làm quen với việc đọc trực tiếp thông số phần cứng, tiến trình và khay hệ thống của OS.

mini-htop (ratatui + sysinfo): Công cụ theo dõi CPU từng nhân, RAM, ổ đĩa, lưu lượng mạng ngay trong Terminal với biểu đồ trực quan, hỗ trợ tìm và kill tiến trình bằng phím tắt.

clipboard-vault (arboard + rusqlite): Chạy ngầm ghi lại toàn bộ lịch sử những gì bạn đã Ctrl+C, cho phép tìm kiếm lại và copy lại tức thì.

file-organizer (notify + walkdir): Theo dõi thư mục Downloads theo thời gian thực; hễ có file mới tải về là tự động phân loại vào các thư mục Images/, Docs/, Archives/, Installers/.

- Nhóm 2: Tự động hóa PC, Phím tắt & Màn hình (PC Automation)
Khai thác các crate điều khiển chuột, bàn phím và chụp màn hình tốc độ cao.

auto-macro (enigo + rdev): Lắng nghe thao tác chuột/bàn phím toàn cục (Global Hook), ghi lại kịch bản thao tác lặp lại và phát lại tự động bằng phím tắt.

smart-capture (xcap + image): Chụp ảnh màn hình hoặc từng cửa sổ cụ thể ở tốc độ cao, tự động cắt (crop), đóng dấu thời gian/watermark và nén lưu ra PNG/JPEG.

tray-launcher (tray-icon + global-hotkey): Ứng dụng chạy ẩn gọn dưới khay hệ thống (System Tray) của Windows, bấm tổ hợp phím toàn cục để kích hoạt nhanh script hoặc mở công cụ.

- Nhóm 3: Ứng dụng Desktop GUI thuần Rust (Native, không Electron)
Xây giao diện đồ họa mượt 60fps bằng egui (eframe) — biên dịch ra đúng 1 file .exe vài MB, chạy cả Windows lẫn Linux.

rust-md-pad (eframe + egui): Trình ghi chú Markdown chia đôi màn hình (bên trái gõ, bên phải preview trực tiếp), mở/lưu file cực nhanh và đếm từ.

lan-drop (eframe + tokio + UDP/TCP): Ứng dụng gửi file nội bộ giống AirDrop trong mạng LAN — tự động phát hiện máy khác cùng Wi-Fi qua UDP Broadcast và kéo thả gửi file tốc độ cao.

- Nhóm 4: Điều khiển PC từ xa (Remote PC Agent)
Kết hợp toàn bộ kiến thức mạng (WebSocket/TCP) với điều khiển phần cứng PC.

pc-remote-agent (tokio + axum + xcap + enigo + sysinfo): Chạy 1 agent nhẹ trên PC, mở giao diện điều khiển từ trình duyệt hoặc điện thoại để xem ảnh màn hình live, theo dõi CPU/RAM, chạy lệnh hệ thống và điều khiển chuột/bàn phím từ xa.

- Nhóm 5: Âm thanh, Webcam & Đa phương tiện (Multimedia I/O)
Tương tác trực tiếp với card âm thanh, micro và camera trên PC ở độ trễ cực thấp.

mic-meter (cpal + ratatui): Thu âm trực tiếp từ micro theo thời gian thực, tính biên độ âm thanh (dB) và vẽ sóng âm / thanh VU-meter sống động ngay trên Terminal.

cam-snap (nokhwa + image): Mở Webcam trực tiếp bằng Rust, chụp ảnh định kỳ, phát hiện chuyển động (so sánh sai khác pixel giữa 2 frame liên tiếp) và tự lưu ảnh khi có người đi qua.

mini-audio-player (rodio + eframe): Trình phát nhạc MP3/FLAC/WAV siêu nhẹ (~3MB RAM), có thanh tua, chỉnh âm lượng và danh sách phát.

- Nhóm 6: Giao tiếp Phần cứng, Cổng Serial & Thiết bị Ngoại vi (Hardware & USB)
Biến PC thành trạm điều khiển thiết bị ngoài qua cổng COM, USB HID và Bluetooth.

serial-monitor (serialport + ratatui): Công cụ đọc/ghi cổng COM (UART) thay thế PuTTY/Arduino Serial Monitor — hỗ trợ lọc log theo màu, tự động kết nối lại khi rút cắm USB và ghi log ra file.

ble-scanner (btleplug + tokio): Quét các thiết bị Bluetooth Low Energy (BLE) xung quanh PC, đọc cường độ tín hiệu (RSSI), dịch vụ GATT và theo dõi pin thiết bị.

hid-macro-pad (hidapi): Đọc trực tiếp gói tin thô từ bàn phím phụ, tay cầm chơi game hoặc thiết bị USB HID để gán chức năng riêng trên PC.

- Nhóm 7: Hệ điều hành Sâu & Bảo mật Cục bộ (OS Internals & Security)
Chạm thẳng vào Windows API (windows crate chính chủ Microsoft) và mã hóa dữ liệu trên máy.

win-window-manager (windows): Liệt kê toàn bộ cửa sổ đang mở, tự động chia bố cục (tiling: nửa trái/nửa phải/4 góc), ẩn hiện cửa sổ hoặc ghim "Always on Top" bằng phím tắt.

file-vault (aes-gcm + argon2 + rpassword): Công cụ khóa và mã hóa file/thư mục cục bộ bằng mật khẩu (chuẩn AES-256-GCM), hỗ trợ kéo thả hoặc chạy qua CLI.

process-watchdog (sysinfo + windows): Giám sát 1 danh sách ứng dụng quan trọng; nếu app bị crash hoặc ăn quá mức RAM/CPU cho phép thì tự động ghi log và khởi động lại.

- Nhóm 8: Ứng dụng Desktop lai Web & Tự động hóa Trình duyệt (Tauri & Browser)
Dành cho các app cần giao diện phức tạp nhưng vẫn giữ lõi Rust siêu nhẹ.

tauri-note-app (tauri + HTML/JS): App Desktop thực thụ dùng WebView có sẵn của Windows (file cài chỉ ~3-5MB thay vì ~150MB của Electron), backend Rust xử lý đọc/ghi file và SQLite.

cdp-inspector (tokio-tungstenite + reqwest): Kết nối thẳng vào Chrome DevTools Protocol (WebSocket) từ Rust để điều khiển tab trình duyệt, chụp ảnh trang web và trích xuất DOM mà không cần Selenium/Playwright.

- Nhóm 9: Đồ họa, Mô phỏng & Công cụ Trực quan (Graphics & Real-time)
Khai thác GPU của PC trực tiếp từ Rust.

realtime-plotter (eframe + egui_plot): Công cụ vẽ biểu đồ thời gian thực 60fps cho dữ liệu cảm biến, tín hiệu mạng hoặc log hệ thống (zoom, kéo thả mượt).

2d-physics-sandbox (macroquad): Cửa sổ mô phỏng vật lý 2D đơn giản (trọng lực, va chạm, nảy bóng, vẽ vật cản bằng chuột) để nắm vòng lặp game loop và render 60fps.

- Nhóm 10: Mạng Tầng thấp, Bắt gói tin & Chặn quảng cáo (Local Networking)
Can thiệp trực tiếp vào lưu lượng mạng ra/vào máy tính.

mini-pihole (tokio + UDP/DNS): Chạy một DNS Server cục bộ ngay trên PC; tự động chặn các tên miền quảng cáo/tracking theo file blocklist và chuyển tiếp các tên miền sạch ra 1.1.1.1.

net-sniffer (pnet / pcap): Bắt và phân tích gói tin mạng (TCP/UDP/ICMP/HTTP) đi qua card Wi-Fi/Ethernet theo thời gian thực — giống Wireshark thu nhỏ trong Terminal.

fast-port-scanner (tokio): Quét hàng nghìn cổng TCP trên mạng LAN trong vài giây bằng async concurrency để kiểm tra thiết bị và dịch vụ đang mở.

- Nhóm 11: AI Cục bộ & Xử lý Thông minh trên PC (Local AI Inference)
Chạy trực tiếp các mô hình AI nhẹ bằng CPU/GPU trên máy, không cần gọi API ngoài.

onnx-vision-cam (ort + nokhwa + image): Nạp mô hình ONNX (như YOLO) chạy trực tiếp trên PC để nhận diện vật thể từ Webcam theo thời gian thực.

voice-to-command (cpal + whisper-rs): Thu âm giọng nói từ micro, chuyển thành văn bản offline bằng Whisper và tự động thực thi lệnh trên PC (mở app, gõ phím, chạy script).

semantic-file-search (ort + sqlite): Đọc các file .txt/.md trong máy, tạo vector embedding cục bộ và tìm kiếm tài liệu theo ngữ nghĩa (không cần khớp chính xác từ khóa).


- Nhóm 12: Lưu trữ, Nén & Đồng bộ Hiệu năng cao (Storage & Parallelism)
Tận dụng tối đa đa nhân CPU (rayon) và tốc độ I/O của Rust.

dedup-scanner (rayon + blake3 + walkdir): Quét toàn bộ ổ đĩa đa luồng, băm nội dung bằng blake3 (nhanh nhất hiện nay) để tìm và dọn sạch các file trùng lặp trong vài giây.

mini-rsync (tokio + blake3): Đồng bộ thư mục giữa 2 máy hoặc 2 ổ đĩa theo cơ chế chỉ gửi phần thay đổi (delta) thay vì copy lại cả file lớn.

fast-backup (tar + zstd): Công cụ nén sao lưu thư mục dự án tự động (bỏ qua target/, node_modules/), nén siêu nhanh bằng zstd và đặt lịch chạy định kỳ.

- Nhóm 13: Kiến trúc Plugin & Tăng tốc Đa ngôn ngữ (Sandbox & FFI)
Mở rộng ứng dụng PC hoặc dùng Rust làm lõi tăng tốc cho các ngôn ngữ khác.

wasm-plugin-host (wasmtime): Viết một ứng dụng PC cho phép nạp và chạy các file plugin .wasm của bên thứ 3 trong môi trường sandbox an toàn (không thể đọc trộm file hay làm crash app chính).

rust-for-python (pyo3 + maturin): Viết các hàm xử lý nặng (ảnh, tìm kiếm, tính toán) bằng Rust rồi đóng gói thành thư viện .pyd để gọi trực tiếp bằng import trong Python trên PC.