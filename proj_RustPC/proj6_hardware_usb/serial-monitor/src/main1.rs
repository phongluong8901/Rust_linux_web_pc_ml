// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use serialport::SerialPortType; // Phân loại cổng (USB, Bluetooth, PCI...) để in tên chip UART
use std::env; // Đọc tham số dòng lệnh (`list` | `open <port> [baud]`)
use std::io::{self, BufRead, Read, Write}; // Đọc/ghi dữ liệu cổng COM và đọc lệnh từ bàn phím (stdin)
use std::sync::{
    atomic::{AtomicBool, Ordering}, // Cờ báo dừng an toàn giữa luồng đọc và luồng ghi
    Arc,
};
use std::thread; // Chạy luồng đọc cổng COM song song với luồng gõ lệnh
use std::time::Duration; // Thiết lập timeout đọc cổng COM để không bị treo cứng

// --- 2. LỆNH 1: LIỆT KÊ TẤT CẢ CỔNG COM ĐANG KẾT NỐI ---
fn list_ports() -> Result<(), Box<dyn std::error::Error>> {
    let ports = serialport::available_ports()?;
    if ports.is_empty() {
        println!("Khong tim thay cong COM/Serial nao dang cam tren may.");
        return Ok(());
    }

    println!("Danh sach cong COM tim thay ({}):", ports.len());
    for p in ports {
        // Nếu là thiết bị USB-UART (CH340, CP2102, FTDI, ESP32-S3 USB JTAG...) -> in thêm VID:PID và tên
        let detail = match p.port_type {
            SerialPortType::UsbPort(info) => {
                let prod = info.product.unwrap_or_else(|| "USB Serial".into());
                format!("{prod} (VID:{:04X} PID:{:04X})", info.vid, info.pid)
            }
            SerialPortType::BluetoothPort => "Bluetooth Serial".into(),
            SerialPortType::PciPort => "PCI Serial".into(),
            SerialPortType::Unknown => "Unknown".into(),
        };
        println!("  - {:8} | {detail}", p.port_name);
    }
    Ok(())
}

// --- 3. LỆNH 2: MỞ CỔNG COM & ĐỌC/GHI 2 CHIỀU ---

fn open_serial(port_name: &str, baud_rate: u32) -> Result<(), Box<dyn std::error::Error>> {
    println!("[SERIAL] Dang mo {port_name} @ {baud_rate} baud...");

    // Mở cổng COM với timeout 100ms để luồng đọc có thể kiểm tra cờ dừng định kỳ
    let mut writer = serialport::new(port_name, baud_rate)
        .timeout(Duration::from_millis(100))
        .open()?;

    // Nhân bản tay cầm (handle) cổng COM: 1 bản cho luồng đọc, 1 bản cho luồng ghi
    let mut reader = writer.try_clone()?;

    println!("[OK] Da ket noi! Go lenh roi bam Enter de gui xuong thiet bi (go 'exit' hoac Ctrl+C de thoat).\n");

    let running = Arc::new(AtomicBool::new(true));
    let running_reader = Arc::clone(&running);

    // Luồng nền chuyên đọc dữ liệu từ thiết bị đẩy lên và in thẳng ra màn hình
    let read_handle = thread::spawn(move || {
        let mut buf = [0_u8; 1024];
        while running_reader.load(Ordering::Relaxed) {
            match reader.read(&mut buf) {
                Ok(n) if n > 0 => {
                    let text = String::from_utf8_lossy(&buf[..n]);
                    print!("{text}");
                    let _ = io::stdout().flush();
                }
                Ok(_) => {}
                // TimedOut là bình thường khi thiết bị chưa gửi gì trong 100ms -> bỏ qua và đọc tiếp
                Err(ref e) if e.kind() == io::ErrorKind::TimedOut => continue,
                Err(e) => {
                    eprintln!("\n[MAT KET NOI] Loi doc cong COM: {e}");
                    running_reader.store(false, Ordering::Relaxed);
                    break;
                }
            }
        }
    });

    // Luồng chính đọc từng dòng từ bàn phím (stdin) rồi gửi xuống cổng COM
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        if !running.load(Ordering::Relaxed) {
            break;
        }
        let text = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if text.trim().eq_ignore_ascii_case("exit") {
            break;
        }

        // Gửi kèm \r\n (chuẩn kết thúc dòng của hầu hết firmware UART / AT command)
        let payload = format!("{text}\r\n");
        if let Err(e) = writer.write_all(payload.as_bytes()) {
            eprintln!("[LOI GHI] {e}");
            break;
        }
        let _ = writer.flush();
    }

    // Dừng luồng đọc sạch sẽ trước khi thoát
    running.store(false, Ordering::Relaxed);
    let _ = read_handle.join();
    println!("\n[SERIAL] Da dong cong {port_name}.");
    Ok(())
}
// --- 4. HÀM MAIN ĐIỀU PHỐI LỆNH ---

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("list") => list_ports()?,
        Some("open") => {
            let Some(port) = args.get(2) else {
                eprintln!("Thieu ten cong COM! Vi du: cargo run -- open COM3 115200");
                return Ok(());
            };
            let baud = args
                .get(3)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(115200);
            open_serial(port, baud)?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'.");
            eprintln!("Cach dung:");
            eprintln!("  cargo run -- list");
            eprintln!("  cargo run -- open <COMx> [baud_rate]");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra
// PowerShell

// # 1. Xem danh sách các cổng COM đang cắm trên máy
// cargo run -- list

// # 2. Kết nối vào cổng COM (thay COM3 bằng cổng thật trên máy bạn)
// cargo run -- open COM3 115200
// Nếu có mạch USB-UART cắm sẵn (ESP32, STM32, mạch nạp USB-TTL...), log từ mạch sẽ đổ trực tiếp lên terminal và bạn có thể gõ lệnh + Enter để gửi ngược xuống mạch.
