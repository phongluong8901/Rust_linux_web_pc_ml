// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use hidapi::HidApi; // Khởi tạo giao tiếp với hệ thống USB HID của OS
use std::env; // Đọc tham số dòng lệnh (`list` | `dump <VID> <PID>`)

// --- 2. HÀM TIỆN ÍCH ---

// Chuyển chuỗi hex (vd: "046D" hoặc "0x046D") sang số u16
fn parse_hex_u16(s: &str) -> Result<u16, String> {
    let clean = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    u16::from_str_radix(clean, 16).map_err(|e| format!("Gia tri hex '{s}' khong hop le: {e}"))
}

// Chuyển mảng byte thô sang chuỗi HEX dễ đọc (vd: "01 00 FF 80")
fn format_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<String>>()
        .join(" ")
}

// --- 3. LỆNH 1: LIỆT KÊ TOÀN BỘ THIẾT BỊ USB HID ĐANG CẮM ---

fn list_hid_devices(api: &HidApi) {
    let devices: Vec<_> = api.device_list().collect();
    if devices.is_empty() {
        println!("Khong tim thay thiet bi USB HID nao.");
        return;
    }

    println!("Tim thay {} giao dien USB HID:\n", devices.len());
    println!(
        "{:<11} | {:<11} | {:<20} | {}",
        "VID:PID", "Usage", "Hang san xuat", "Ten san pham"
    );
    println!("{}", "-".repeat(78));

    for dev in devices {
        let vid_pid = format!("{:04X}:{:04X}", dev.vendor_id(), dev.product_id());
        // Usage Page + Usage giúp phân biệt loại thiết bị (vd: 0001:0006 là bàn phím, 0001:0005 là gamepad)
        let usage = format!("{:04X}:{:04X}", dev.usage_page(), dev.usage());
        let mfg: String = dev
            .manufacturer_string()
            .unwrap_or("-")
            .chars()
            .take(20)
            .collect();
        let prod = dev.product_string().unwrap_or("(Khong ten)");

        println!("{:<11} | {:<11} | {:<20} | {}", vid_pid, usage, mfg, prod);
    }
}

// --- 4. LỆNH 2: MỞ THIẾT BỊ & ĐỌC GÓI TIN THÔ THỜI GIAN THỰC ---

fn dump_hid_reports(api: &HidApi, vid: u16, pid: u16) -> Result<(), Box<dyn std::error::Error>> {
    println!("[HID] Dang mo thiet bi VID={vid:04X} PID={pid:04X}...");

    // Mở thiết bị HID đầu tiên khớp cặp VID:PID
    let device = api.open(vid, pid)?;
    let prod = device
        .get_product_string()
        .ok()
        .flatten()
        .unwrap_or_else(|| "Unknown HID".into());

    println!("[OK] Da ket noi: '{prod}'");
    println!("[HID] Hay bam nut / xoay num tren thiet bi de xem goi tin tho (Ctrl+C de dung)...\n");

    let mut buf = [0_u8; 64]; // Gói tin HID chuẩn USB Full-Speed thường tối đa 64 byte
    let mut packet_count = 0_u64;

    loop {
        // Đọc với timeout 200ms để không khóa cứng luồng
        let n = device.read_timeout(&mut buf, 200)?;
        if n > 0 {
            packet_count += 1;
            println!(
                "[#{packet_count:04}] ({n:2} bytes) {}",
                format_hex(&buf[..n])
            );
        }
    }
}

// --- 5. HÀM MAIN ĐIỀU PHỐI LỆNH ---

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    let api = HidApi::new()?;

    match args.get(1).map(String::as_str) {
        None | Some("list") => list_hid_devices(&api),
        Some("dump") => {
            let (Some(vid_str), Some(pid_str)) = (args.get(2), args.get(3)) else {
                eprintln!("Thieu VID/PID! Vi du: cargo run -- dump 046D C52B");
                return Ok(());
            };
            let vid = parse_hex_u16(vid_str)?;
            let pid = parse_hex_u16(pid_str)?;
            dump_hid_reports(&api, vid, pid)?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'.");
            eprintln!("Cach dung:");
            eprintln!("  cargo run -- list");
            eprintln!("  cargo run -- dump <VID_HEX> <PID_HEX>");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra
// PowerShell

// # 1. Liệt kê tất cả thiết bị USB HID đang cắm trên PC
// cargo run -- list

// # 2. Thay <VID> <PID> bằng mã của tay cầm / tai nghe / macro pad trong bảng trên để xem byte thô
// cargo run -- dump 046D C52B
