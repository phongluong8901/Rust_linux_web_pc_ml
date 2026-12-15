// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use eframe::egui; // Thư viện vẽ giao diện GUI
use std::fs::{self, File}; // Tạo thư mục nhận và đọc/ghi file
use std::io::{self, Read, Write}; // Đọc/ghi luồng byte (file & socket mạng)
use std::net::{TcpListener, TcpStream}; // TCP Server (nhận) và TCP Client (gửi)
use std::path::{Path, PathBuf}; // Xử lý đường dẫn file đa nền tảng
use std::sync::{Arc, Mutex}; // Chia sẻ danh sách log an toàn giữa luồng mạng và luồng GUI
use std::thread; // Chạy mạng ở luồng nền để không làm đơ cửa sổ GUI
use std::time::Duration; // Hẹn nhịp vẽ lại GUI để cập nhật log mới

const RECEIVE_DIR: &str = "received"; // Thư mục mặc định lưu các file nhận được
const CHUNK_SIZE: usize = 64 * 1024; // Truyền từng gói 64KB để ăn ít RAM kể cả với file vài GB

// --- 2. HÀM TIỆN ÍCH ---

// Ghi thêm 1 dòng log vào danh sách dùng chung (khóa Mutex ngắn rồi nhả ngay)
fn push_log(logs: &Arc<Mutex<Vec<String>>>, msg: impl Into<String>) {
    if let Ok(mut guard) = logs.lock() {
        guard.push(msg.into());
    }
}

// Chỉ giữ lại tên file gốc (chặn trường hợp phía gửi truyền tên chứa "../" gây ghi đè ngoài thư mục)
fn safe_file_name(raw: &str) -> String {
    Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("received_file.bin")
        .to_string()
}

// --- 3. PHÍA NHẬN (TCP SERVER) ---

// Xử lý 1 kết nối gửi file đến: đọc header (tên + dung lượng) rồi ghi luồng dữ liệu ra ổ đĩa
fn handle_incoming(mut stream: TcpStream, logs: &Arc<Mutex<Vec<String>>>) -> io::Result<()> {
    let peer = stream
        .peer_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| "unknown".into());

    // 1. Đọc 4 byte đầu tiên: độ dài tên file (u32 big-endian)
    let mut name_len_buf = [0_u8; 4];
    stream.read_exact(&mut name_len_buf)?;
    let name_len = u32::from_be_bytes(name_len_buf) as usize;

    // 2. Đọc đúng `name_len` byte tiếp theo để lấy tên file UTF-8
    let mut name_buf = vec![0_u8; name_len];
    stream.read_exact(&mut name_buf)?;
    let raw_name = String::from_utf8_lossy(&name_buf);
    let file_name = safe_file_name(&raw_name);

    // 3. Đọc 8 byte tiếp theo: tổng kích thước file (u64 big-endian)
    let mut size_buf = [0_u8; 8];
    stream.read_exact(&mut size_buf)?;
    let file_size = u64::from_be_bytes(size_buf);

    push_log(
        logs,
        format!("[NHAN] Tu {peer}: '{file_name}' ({file_size} bytes)..."),
    );

    // 4. Tạo thư mục `received/` và mở file đích để ghi từng chunk 64KB
    fs::create_dir_all(RECEIVE_DIR)?;
    let out_path = PathBuf::from(RECEIVE_DIR).join(&file_name);
    let mut out_file = File::create(&out_path)?;

    let mut remaining = file_size;
    let mut buf = vec![0_u8; CHUNK_SIZE];
    while remaining > 0 {
        let to_read = (remaining as usize).min(CHUNK_SIZE);
        let n = stream.read(&mut buf[..to_read])?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Ket noi bi ngat giua chung",
            ));
        }
        out_file.write_all(&buf[..n])?;
        remaining -= n as u64;
    }

    push_log(logs, format!("[OK] Da luu xong: {}", out_path.display()));
    Ok(())
}

// Khởi chạy luồng nền lắng nghe kết nối TCP trên cổng `port`
fn start_server_thread(port: u16, logs: Arc<Mutex<Vec<String>>>) {
    thread::spawn(move || {
        let addr = format!("0.0.0.0:{port}");
        let listener = match TcpListener::bind(&addr) {
            Ok(l) => l,
            Err(e) => {
                push_log(&logs, format!("[LOI] Khong mo duoc cong {port}: {e}"));
                return;
            }
        };

        push_log(
            &logs,
            format!("[SERVER] Dang lang nghe tai {addr} -> luu vao '{RECEIVE_DIR}/'"),
        );

        // Chấp nhận lần lượt từng kết nối gửi file đến
        for incoming in listener.incoming() {
            match incoming {
                Ok(stream) => {
                    let logs_clone = Arc::clone(&logs);
                    thread::spawn(move || {
                        if let Err(e) = handle_incoming(stream, &logs_clone) {
                            push_log(&logs_clone, format!("[LOI NHAN] {e}"));
                        }
                    });
                }
                Err(e) => push_log(&logs, format!("[LOI ACCEPT] {e}")),
            }
        }
    });
}

// --- 4. PHÍA GỬI (TCP CLIENT) ---

// Kết nối tới `target_addr` (vd: 127.0.0.1:9000), gửi header rồi đẩy từng chunk 64KB
fn send_file_thread(target_addr: String, file_path: PathBuf, logs: Arc<Mutex<Vec<String>>>) {
    thread::spawn(move || {
        let result: io::Result<()> = (|| {
            let file_name = file_path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "Ten file khong hop le")
                })?;

            let mut file = File::open(&file_path)?;
            let file_size = file.metadata()?.len();

            push_log(
                &logs,
                format!(
                    "[GUI] Ket noi toi {target_addr} de gui '{file_name}' ({file_size} bytes)..."
                ),
            );

            let mut stream = TcpStream::connect(&target_addr)?;

            // 1. Gửi header: [4 byte độ dài tên] + [tên file] + [8 byte kích thước]
            let name_bytes = file_name.as_bytes();
            stream.write_all(&(name_bytes.len() as u32).to_be_bytes())?;
            stream.write_all(name_bytes)?;
            stream.write_all(&file_size.to_be_bytes())?;

            // 2. Đọc file theo từng mảng 64KB và đẩy thẳng qua socket TCP
            let mut buf = vec![0_u8; CHUNK_SIZE];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                stream.write_all(&buf[..n])?;
            }
            stream.flush()?;

            push_log(&logs, format!("[OK] Da gui thanh cong '{file_name}'!"));
            Ok(())
        })();

        if let Err(e) = result {
            push_log(&logs, format!("[LOI GUI] {e}"));
        }
    });
}

// --- 5. TRẠNG THÁI & GIAO DIỆN GUI (EGUI) ---

struct LanDropApp {
    listen_port: String,            // Cổng mở Server nhận (mặc định 9000)
    server_started: bool,           // Đánh dấu đã bật Server hay chưa
    target_addr: String,            // Địa chỉ máy nhận (IP:Port)
    selected_file: Option<PathBuf>, // File người dùng đã chọn để gửi
    logs: Arc<Mutex<Vec<String>>>,  // Nhật ký hoạt động chia sẻ với các luồng mạng
}

impl Default for LanDropApp {
    fn default() -> Self {
        Self {
            listen_port: "9000".into(),
            server_started: false,
            target_addr: "127.0.0.1:9000".into(), // Mặc định localhost để tự test trên 1 máy
            selected_file: None,
            logs: Arc::new(Mutex::new(vec![
                "San sang! Hay bat Server Nhan roi thu gui 1 file toi 127.0.0.1:9000.".into(),
            ])),
        }
    }
}

impl eframe::App for LanDropApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Yêu cầu vẽ lại mỗi 200ms để log từ luồng mạng hiện lên ngay lập tức
        ctx.request_repaint_after(Duration::from_millis(200));

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("LAN Drop — Gui/Nhan File Qua Mang LAN");
            ui.separator();

            // --- Khu vực 1: NHẬN FILE (TCP SERVER) ---
            ui.group(|ui| {
                ui.label(egui::RichText::new("1. Nhan File (TCP Server)").strong());
                ui.horizontal(|ui| {
                    ui.label("Cong (Port):");
                    ui.add_enabled(
                        !self.server_started,
                        egui::TextEdit::singleline(&mut self.listen_port).desired_width(80.0),
                    );

                    if !self.server_started {
                        if ui.button("Bat Server Nhan").clicked() {
                            match self.listen_port.trim().parse::<u16>() {
                                Ok(port) => {
                                    self.server_started = true;
                                    start_server_thread(port, Arc::clone(&self.logs));
                                }
                                Err(_) => push_log(&self.logs, "[LOI] Cong phai la so 1..65535"),
                            }
                        }
                    } else {
                        ui.colored_label(egui::Color32::from_rgb(80, 200, 120), "Dang chay...");
                    }
                });
            });

            ui.add_space(8.0);

            // --- Khu vực 2: GỬI FILE (TCP CLIENT) ---
            ui.group(|ui| {
                ui.label(egui::RichText::new("2. Gui File (TCP Client)").strong());
                ui.horizontal(|ui| {
                    ui.label("Dia chi dich (IP:Port):");
                    ui.add(egui::TextEdit::singleline(&mut self.target_addr).desired_width(180.0));
                });

                ui.horizontal(|ui| {
                    if ui.button("Chon File...").clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_file() {
                            self.selected_file = Some(path);
                        }
                    }

                    let file_label = match &self.selected_file {
                        Some(p) => p.display().to_string(),
                        None => "(Chua chon file nao)".into(),
                    };
                    ui.label(file_label);
                });

                let can_send = self.selected_file.is_some() && !self.target_addr.trim().is_empty();
                if ui
                    .add_enabled(can_send, egui::Button::new("Gui File Ngay"))
                    .clicked()
                {
                    if let Some(path) = self.selected_file.clone() {
                        send_file_thread(
                            self.target_addr.trim().to_string(),
                            path,
                            Arc::clone(&self.logs),
                        );
                    }
                }
            });

            ui.add_space(8.0);

            // --- Khu vực 3: NHẬT KÝ HOẠT ĐỘNG (LOGS) ---
            ui.label(egui::RichText::new("3. Nhat ky truyen file").strong());
            egui::ScrollArea::vertical()
                .stick_to_bottom(true) // Tự cuộn xuống dòng log mới nhất
                .show(ui, |ui| {
                    if let Ok(guard) = self.logs.lock() {
                        for line in guard.iter() {
                            ui.monospace(line);
                        }
                    }
                });
        });
    }
}

// --- 6. HÀM MAIN KHỞI CHẠY ỨNG DỤNG ---

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([640.0, 520.0])
            .with_min_inner_size([480.0, 380.0]),
        ..Default::default()
    };

    eframe::run_native(
        "lan-drop (RustPC)",
        options,
        Box::new(|_cc| Ok(Box::new(LanDropApp::default()))),
    )
}

// 4. Chạy và kiểm tra ngay trên 1 máy
// PowerShell

// cargo run
// Bấm Bat Server Nhan (cổng 9000).

// Bấm Chon File... chọn 1 file bất kỳ (ảnh, PDF hoặc file nén).

// Giữ nguyên địa chỉ 127.0.0.1:9000 rồi bấm Gui File Ngay → khung nhật ký sẽ báo [OK] Da gui thanh cong và [OK] Da luu xong: received\....

// Kiểm tra file nhận được trong thư mục received\.
