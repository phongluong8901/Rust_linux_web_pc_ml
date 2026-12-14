// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use std::env; // Đọc tham số dòng lệnh sau `cargo run -- ...`
use std::fs; // Tạo thư mục `captures/` nếu chưa tồn tại
use std::path::PathBuf; // Ghép đường dẫn file đầu ra đa nền tảng
use std::time::{Instant, SystemTime, UNIX_EPOCH}; // Đo tốc độ chụp (ms) và tạo dấu thời gian cho tên file
use xcap::Monitor; // Đại diện cho từng màn hình vật lý đang kết nối PC

// Thư mục mặc định lưu toàn bộ ảnh chụp
const OUTPUT_DIR: &str = "captures";

// --- 2. HÀM TIỆN ÍCH ---

// Lấy thời điểm hiện tại dạng số giây Unix để đặt tên file không bị trùng
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// --- 3. LỆNH 1: LIỆT KÊ TẤT CẢ MÀN HÌNH ---

fn list_monitors() -> Result<(), Box<dyn std::error::Error>> {
    // Lấy danh sách toàn bộ màn hình đang gắn vào máy
    let monitors = Monitor::all()?;
    if monitors.is_empty() {
        println!("Khong tim thay man hinh nao.");
        return Ok(());
    }

    println!("Danh sach man hinh ({}):", monitors.len());
    for (idx, m) in monitors.iter().enumerate() {
        let primary_tag = if m.is_primary() { " [PRIMARY]" } else { "" };
        println!(
            "  [{idx}] {} — {}x{} tai ({}, {}){}",
            m.name(),   // Tên thiết bị màn hình (vd: \\.\DISPLAY1)
            m.width(),  // Chiều rộng (pixel)
            m.height(), // Chiều cao (pixel)
            m.x(),      // Tọa độ X trên không gian đa màn hình
            m.y(),      // Tọa độ Y trên không gian đa màn hình
            primary_tag
        );
    }
    Ok(())
}

// --- 4. LỆNH 2: CHỤP MÀN HÌNH VÀ LƯU RA FILE PNG ---

fn capture_screen(monitor_idx: Option<usize>) -> Result<(), Box<dyn std::error::Error>> {
    let monitors = Monitor::all()?;
    if monitors.is_empty() {
        eprintln!("Loi: Khong tim thay man hinh nao de chup.");
        return Ok(());
    }

    // Nếu người dùng truyền chỉ số màn hình -> lấy màn hình đó;
    // ngược lại ưu tiên màn hình chính (primary), không có thì lấy màn hình đầu tiên [0].
    let target = match monitor_idx {
        Some(idx) => monitors
            .get(idx)
            .ok_or_else(|| format!("Khong ton tai man hinh [{idx}]"))?,
        None => monitors
            .iter()
            .find(|m| m.is_primary())
            .unwrap_or(&monitors[0]),
    };

    // Đo thời gian chụp khung hình từ GPU/OS
    let t0 = Instant::now();
    let img = target.capture_image()?; // Trả về image::RgbaImage
    let capture_ms = t0.elapsed().as_millis();

    // Tạo thư mục `captures/` nếu chưa có và ghép tên file
    fs::create_dir_all(OUTPUT_DIR)?;
    let out_path = PathBuf::from(OUTPUT_DIR).join(format!("screen_{}.png", now_secs()));

    // Đo thời gian nén và ghi file PNG xuống ổ đĩa
    let t1 = Instant::now();
    img.save(&out_path)?;
    let save_ms = t1.elapsed().as_millis();

    println!(
        "[OK] Da chup '{}' ({}x{}) -> {}",
        target.name(),
        img.width(),
        img.height(),
        out_path.display()
    );
    println!(
        "[INFO] Thoi gian: chup {}ms | luu PNG {}ms",
        capture_ms, save_ms
    );
    Ok(())
}

// --- 5. HÀM MAIN ĐIỀU PHỐI LỆNH ---

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("screen") => {
            // Cho phép truyền thêm chỉ số màn hình: `cargo run -- screen 0`
            let idx = args.get(2).and_then(|s| s.parse::<usize>().ok());
            capture_screen(idx)?;
        }
        Some("monitors") => list_monitors()?,
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'. Ho tro: monitors | screen [index]");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra
// PowerShell

// # 1. Xem danh sách màn hình và độ phân giải
// cargo run -- monitors

// # 2. Chụp màn hình chính và lưu vào thư mục captures/
// cargo run -- screen

// # 3. Mở xem ảnh vừa chụp
// explorer .\captures
