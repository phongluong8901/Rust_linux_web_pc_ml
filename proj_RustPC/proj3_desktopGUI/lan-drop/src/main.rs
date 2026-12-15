// 2. Chạy và kiểm tra
// PowerShell

// cargo run
// Bấm Bat Server Nhan — dòng IP LAN cua may sẽ hiển thị đúng địa chỉ IP nội bộ của máy (vd: 192.168.1.x:9000).

// Kéo-thả một file dung lượng lớn một chút (vài chục MB đến vài trăm MB) từ Explorer thả thẳng vào cửa sổ lan-drop rồi bấm Gui File Ngay để thấy thanh ProgressBar chạy và tốc độ MB/s nhảy số trực tiếp.

use eframe::egui;
use std::collections::HashMap; // [M] Lưu danh sách các máy đang bật lan-drop trong mạng LAN
use std::env; // [M] Đọc tên máy tính (COMPUTERNAME / HOSTNAME)
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const RECEIVE_DIR: &str = "received";
const CHUNK_SIZE: usize = 64 * 1024;
const DISCOVERY_PORT: u16 = 9999; // [M] Cổng UDP dùng chung để phát & nghe tín hiệu dò tìm LAN

#[derive(Default, Clone)]
struct TransferProgress {
    active: bool,
    label: String,
    done: u64,
    total: u64,
    speed_mbps: f64,
}

// [M] Thông tin 1 thiết bị tìm thấy trong mạng LAN
#[derive(Clone)]
struct PeerInfo {
    name: String,
    addr: String,       // Vd: "192.168.1.15:9000"
    last_seen: Instant, // Dùng để tự ẩn thiết bị nếu quá 10 giây không còn phát tín hiệu
}

fn push_log(logs: &Arc<Mutex<Vec<String>>>, msg: impl Into<String>) {
    if let Ok(mut guard) = logs.lock() {
        guard.push(msg.into());
    }
}

fn update_progress(
    progress: &Arc<Mutex<TransferProgress>>,
    active: bool,
    label: &str,
    done: u64,
    total: u64,
    elapsed_secs: f64,
) {
    if let Ok(mut p) = progress.lock() {
        p.active = active;
        p.label = label.to_string();
        p.done = done;
        p.total = total;
        p.speed_mbps = if elapsed_secs > 0.001 {
            (done as f64 / 1_048_576.0) / elapsed_secs
        } else {
            0.0
        };
    }
}

fn detect_local_ip() -> String {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
        return "127.0.0.1".into();
    };
    if socket.connect("8.8.8.8:80").is_ok() {
        if let Ok(addr) = socket.local_addr() {
            return addr.ip().to_string();
        }
    }
    "127.0.0.1".into()
}

// [M] Lấy tên máy tính để hiển thị thân thiện trong danh sách thiết bị LAN
fn device_name() -> String {
    env::var("COMPUTERNAME")
        .or_else(|_| env::var("HOSTNAME"))
        .unwrap_or_else(|_| "RustPC".into())
}

// [M] Luồng phát tín hiệu UDP Broadcast mỗi 2 giây báo cho mạng LAN biết máy này đang mở Server nhận
fn start_udp_beacon(port: u16, logs: Arc<Mutex<Vec<String>>>) {
    thread::spawn(move || {
        let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
            push_log(&logs, "[LOI UDP] Khong mo duoc socket phat tin hieu LAN.");
            return;
        };
        if let Err(e) = socket.set_broadcast(true) {
            push_log(
                &logs,
                format!("[LOI UDP] Khong bat duoc che do broadcast: {e}"),
            );
            return;
        }

        let name = device_name();
        let payload = format!("LANDROP:{name}:{port}");
        let broadcast_addr = format!("255.255.255.255:{DISCOVERY_PORT}");

        loop {
            let _ = socket.send_to(payload.as_bytes(), &broadcast_addr);
            thread::sleep(Duration::from_secs(2));
        }
    });
}

// [M] Luồng lắng nghe gói tin UDP Broadcast từ các máy khác trong mạng LAN
fn start_udp_listener(peers: Arc<Mutex<HashMap<String, PeerInfo>>>, logs: Arc<Mutex<Vec<String>>>) {
    thread::spawn(move || {
        let socket = match UdpSocket::bind(format!("0.0.0.0:{DISCOVERY_PORT}")) {
            Ok(s) => s,
            Err(e) => {
                push_log(
                    &logs,
                    format!("[INFO UDP] Khong mo duoc cong do tim {DISCOVERY_PORT} (co the da co 1 cua so khac dang nghe): {e}"),
                );
                return;
            }
        };

        let mut buf = [0_u8; 256];
        loop {
            let Ok((len, src)) = socket.recv_from(&mut buf) else {
                continue;
            };
            let msg = String::from_utf8_lossy(&buf[..len]);
            // Định dạng gói tin: "LANDROP:<ten_may>:<cong_tcp>"
            let parts: Vec<&str> = msg.trim().split(':').collect();
            if parts.len() == 3 && parts[0] == "LANDROP" {
                let name = parts[1].to_string();
                let tcp_port = parts[2];
                let peer_addr = format!("{}:{tcp_port}", src.ip());

                if let Ok(mut map) = peers.lock() {
                    map.insert(
                        peer_addr.clone(),
                        PeerInfo {
                            name,
                            addr: peer_addr,
                            last_seen: Instant::now(),
                        },
                    );
                }
            }
        }
    });
}

fn safe_file_name(raw: &str) -> String {
    Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("received_file.bin")
        .to_string()
}

fn handle_incoming(
    mut stream: TcpStream,
    logs: &Arc<Mutex<Vec<String>>>,
    progress: &Arc<Mutex<TransferProgress>>,
) -> io::Result<()> {
    let peer = stream
        .peer_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| "unknown".into());

    let mut name_len_buf = [0_u8; 4];
    stream.read_exact(&mut name_len_buf)?;
    let name_len = u32::from_be_bytes(name_len_buf) as usize;

    let mut name_buf = vec![0_u8; name_len];
    stream.read_exact(&mut name_buf)?;
    let raw_name = String::from_utf8_lossy(&name_buf);
    let file_name = safe_file_name(&raw_name);

    let mut size_buf = [0_u8; 8];
    stream.read_exact(&mut size_buf)?;
    let file_size = u64::from_be_bytes(size_buf);

    push_log(
        logs,
        format!("[NHAN] Tu {peer}: '{file_name}' ({file_size} bytes)..."),
    );

    fs::create_dir_all(RECEIVE_DIR)?;
    let out_path = PathBuf::from(RECEIVE_DIR).join(&file_name);
    let mut out_file = File::create(&out_path)?;

    let start = Instant::now();
    let label = format!("Dang nhan: {file_name}");
    update_progress(progress, true, &label, 0, file_size, 0.0);

    let mut received = 0_u64;
    let mut buf = vec![0_u8; CHUNK_SIZE];
    while received < file_size {
        let to_read = ((file_size - received) as usize).min(CHUNK_SIZE);
        let n = stream.read(&mut buf[..to_read])?;
        if n == 0 {
            update_progress(
                progress,
                false,
                "Ngat ket noi",
                received,
                file_size,
                start.elapsed().as_secs_f64(),
            );
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Ket noi bi ngat giua chung",
            ));
        }
        out_file.write_all(&buf[..n])?;
        received += n as u64;
        update_progress(
            progress,
            true,
            &label,
            received,
            file_size,
            start.elapsed().as_secs_f64(),
        );
    }

    let secs = start.elapsed().as_secs_f64().max(0.001);
    let speed = (file_size as f64 / 1_048_576.0) / secs;
    update_progress(
        progress,
        false,
        &format!("Da nhan xong: {file_name}"),
        file_size,
        file_size,
        secs,
    );
    push_log(
        logs,
        format!("[OK] Da luu xong: {} ({speed:.2} MB/s)", out_path.display()),
    );
    Ok(())
}

fn start_server_thread(
    port: u16,
    logs: Arc<Mutex<Vec<String>>>,
    progress: Arc<Mutex<TransferProgress>>,
) {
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

        for incoming in listener.incoming() {
            match incoming {
                Ok(stream) => {
                    let logs_clone = Arc::clone(&logs);
                    let prog_clone = Arc::clone(&progress);
                    thread::spawn(move || {
                        if let Err(e) = handle_incoming(stream, &logs_clone, &prog_clone) {
                            push_log(&logs_clone, format!("[LOI NHAN] {e}"));
                        }
                    });
                }
                Err(e) => push_log(&logs, format!("[LOI ACCEPT] {e}")),
            }
        }
    });
}

fn send_file_thread(
    target_addr: String,
    file_path: PathBuf,
    logs: Arc<Mutex<Vec<String>>>,
    progress: Arc<Mutex<TransferProgress>>,
) {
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

            let name_bytes = file_name.as_bytes();
            stream.write_all(&(name_bytes.len() as u32).to_be_bytes())?;
            stream.write_all(name_bytes)?;
            stream.write_all(&file_size.to_be_bytes())?;

            let start = Instant::now();
            let label = format!("Dang gui: {file_name}");
            update_progress(&progress, true, &label, 0, file_size, 0.0);

            let mut sent = 0_u64;
            let mut buf = vec![0_u8; CHUNK_SIZE];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                stream.write_all(&buf[..n])?;
                sent += n as u64;
                update_progress(
                    &progress,
                    true,
                    &label,
                    sent,
                    file_size,
                    start.elapsed().as_secs_f64(),
                );
            }
            stream.flush()?;

            let secs = start.elapsed().as_secs_f64().max(0.001);
            let speed = (file_size as f64 / 1_048_576.0) / secs;
            update_progress(
                &progress,
                false,
                &format!("Da gui xong: {file_name}"),
                file_size,
                file_size,
                secs,
            );
            push_log(
                &logs,
                format!("[OK] Da gui thanh cong '{file_name}' ({speed:.2} MB/s)!"),
            );
            Ok(())
        })();

        if let Err(e) = result {
            update_progress(&progress, false, "Loi truyen file", 0, 0, 0.0);
            push_log(&logs, format!("[LOI GUI] {e}"));
        }
    });
}

struct LanDropApp {
    local_ip: String,
    listen_port: String,
    server_started: bool,
    target_addr: String,
    selected_file: Option<PathBuf>,
    logs: Arc<Mutex<Vec<String>>>,
    progress: Arc<Mutex<TransferProgress>>,
    peers: Arc<Mutex<HashMap<String, PeerInfo>>>, // [M] Danh sách máy tìm thấy qua UDP
}

impl Default for LanDropApp {
    fn default() -> Self {
        let local_ip = detect_local_ip();
        let logs = Arc::new(Mutex::new(vec![
            "San sang! Dang tu dong do tim cac may bat lan-drop trong mang LAN...".into(),
        ]));
        let peers = Arc::new(Mutex::new(HashMap::new()));

        // [M] Tự động bật luồng lắng nghe UDP Broadcast ngay khi mở ứng dụng
        start_udp_listener(Arc::clone(&peers), Arc::clone(&logs));

        Self {
            local_ip,
            listen_port: "9000".into(),
            server_started: false,
            target_addr: "127.0.0.1:9000".into(),
            selected_file: None,
            logs,
            progress: Arc::new(Mutex::new(TransferProgress::default())),
            peers,
        }
    }
}

impl eframe::App for LanDropApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let dropped_path = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        if let Some(path) = dropped_path {
            if path.is_file() {
                push_log(
                    &self.logs,
                    format!("[CHON] Da tha file: {}", path.display()),
                );
                self.selected_file = Some(path);
            }
        }

        let prog_snapshot = self.progress.lock().map(|p| p.clone()).unwrap_or_default();
        let repaint_ms = if prog_snapshot.active { 50 } else { 200 };
        ctx.request_repaint_after(Duration::from_millis(repaint_ms));

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("LAN Drop — Gui/Nhan File Qua Mang LAN");
            ui.separator();

            // --- Khu vực 1: NHẬN FILE (TCP SERVER + UDP BEACON) ---
            ui.group(|ui| {
                ui.label(egui::RichText::new("1. Nhan File (TCP Server)").strong());
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "May nay: {} ({}:{})",
                        device_name(),
                        self.local_ip,
                        self.listen_port.trim()
                    ));
                });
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
                                    start_server_thread(
                                        port,
                                        Arc::clone(&self.logs),
                                        Arc::clone(&self.progress),
                                    );
                                    // [M] Phát tín hiệu UDP Broadcast để các máy khác tự thấy máy này
                                    start_udp_beacon(port, Arc::clone(&self.logs));
                                }
                                Err(_) => push_log(&self.logs, "[LOI] Cong phai la so 1..65535"),
                            }
                        }
                    } else {
                        ui.colored_label(
                            egui::Color32::from_rgb(80, 200, 120),
                            "Dang chay & phat tin hieu LAN...",
                        );
                    }
                });
            });

            ui.add_space(8.0);

            // [M] --- Khu vực 2: DANH SÁCH THIẾT BỊ TÌM THẤY TRONG MẠNG LAN ---
            ui.group(|ui| {
                ui.label(
                    egui::RichText::new("2. Thiet bi trong mang LAN (bam de chon nhanh)").strong(),
                );
                let active_peers: Vec<PeerInfo> = if let Ok(mut map) = self.peers.lock() {
                    // Tự xóa các thiết bị đã tắt quá 10 giây
                    map.retain(|_, p| p.last_seen.elapsed() < Duration::from_secs(10));
                    map.values().cloned().collect()
                } else {
                    Vec::new()
                };

                if active_peers.is_empty() {
                    ui.weak("Chua thay may nao... (Hay bat 'Bat Server Nhan' tren may dich)");
                } else {
                    ui.horizontal_wrapped(|ui| {
                        for peer in active_peers {
                            let btn_text = format!("{} ({})", peer.name, peer.addr);
                            if ui.button(btn_text).clicked() {
                                self.target_addr = peer.addr.clone();
                                push_log(
                                    &self.logs,
                                    format!("[LAN] Da chon dich: {} ({})", peer.name, peer.addr),
                                );
                            }
                        }
                    });
                }
            });

            ui.add_space(8.0);

            // --- Khu vực 3: GỬI FILE (TCP CLIENT) ---
            ui.group(|ui| {
                ui.label(egui::RichText::new("3. Gui File (TCP Client — Ho tro keo-tha)").strong());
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
                        None => "(Chua chon file — hoac keo-tha file vao day)".into(),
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
                            Arc::clone(&self.progress),
                        );
                    }
                }
            });

            ui.add_space(8.0);

            // --- Khu vực 4: THANH TIẾN ĐỘ & TỐC ĐỘ ---
            if prog_snapshot.total > 0 {
                let ratio =
                    (prog_snapshot.done as f32 / prog_snapshot.total as f32).clamp(0.0, 1.0);
                let done_mb = prog_snapshot.done as f64 / 1_048_576.0;
                let total_mb = prog_snapshot.total as f64 / 1_048_576.0;
                let bar_text = format!(
                    "{} — {:.1}% ({done_mb:.2} / {total_mb:.2} MB | {:.2} MB/s)",
                    prog_snapshot.label,
                    ratio * 100.0,
                    prog_snapshot.speed_mbps
                );
                ui.add(
                    egui::ProgressBar::new(ratio)
                        .text(bar_text)
                        .animate(prog_snapshot.active),
                );
                ui.add_space(6.0);
            }

            // --- Khu vực 5: NHẬT KÝ HOẠT ĐỘNG ---
            ui.label(egui::RichText::new("4. Nhat ky truyen file").strong());
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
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

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([680.0, 620.0])
            .with_min_inner_size([500.0, 440.0]),
        ..Default::default()
    };

    eframe::run_native(
        "lan-drop (RustPC)",
        options,
        Box::new(|_cc| Ok(Box::new(LanDropApp::default()))),
    )
}

// 2. Chạy và kiểm tra
// PowerShell

// cargo run
// Bấm Bat Server Nhan — sau khoảng 2 giây, mục 2. Thiet bi trong mang LAN sẽ tự hiện nút tên máy của bạn kèm địa chỉ IP LAN thật (vd: DESKTOP-XXX (192.168.1.x:9000)).

// Bấm thẳng vào nút đó → ô Dia chi dich tự động điền địa chỉ tương ứng.

// Nếu có máy thứ 2 (hoặc Orange Pi / máy ảo Ubuntu) cùng mạng Wi-Fi/LAN chạy lan-drop, cả hai sẽ tự nhìn thấy nhau ngay mà không cần tra ipconfig. (Trên Windows, nếu Windows Defender Firewall hiện hộp thoại hỏi quyền mạng, chọn Allow access cho Private networks).
