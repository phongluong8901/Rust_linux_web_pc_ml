// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use btleplug::api::{Central, Manager as _, Peripheral as _, ScanFilter}; // Các trait cốt lõi để quét & đọc thông tin BLE
use btleplug::platform::Manager; // Quản lý phần cứng Bluetooth của OS
use std::env; // Đọc tham số dòng lệnh (`scan [giay]`)
use std::time::Duration;

// --- 2. CẤU TRÚC LƯU THÔNG TIN 1 THIẾT BỊ BLE ---

struct BleDeviceRow {
    name: String,
    address: String,
    rssi: i16, // Cường độ tín hiệu (dBm): càng gần 0 càng mạnh (vd: -45 dBm là rất gần)
    service_count: usize, // Số lượng dịch vụ GATT mà thiết bị đang quảng bá
}

// Chuyển chỉ số RSSI (dBm) thành thanh sóng trực quan
fn rssi_bars(rssi: i16) -> &'static str {
    if rssi >= -55 {
        "[####] Rat gan"
    } else if rssi >= -70 {
        "[###-] Gan"
    } else if rssi >= -85 {
        "[##--] Trung binh"
    } else {
        "[#---] Xa"
    }
}

// --- 3. HÀM QUÉT THIẾT BỊ BLE XUNG QUANH ---

async fn scan_ble(secs: u64) -> Result<(), Box<dyn std::error::Error>> {
    // 1. Khởi tạo Bluetooth Manager và lấy card Bluetooth đầu tiên trên máy
    let manager = Manager::new().await?;
    let adapters = manager.adapters().await?;
    let central = adapters
        .into_iter()
        .next()
        .ok_or("Khong tim thay card Bluetooth nao tren may (hay kiem tra da bat Bluetooth chua)!")?;

    println!("[BLE] Dang quet thiet bi xung quanh trong {secs} giay...");

    // 2. Bắt đầu quét tất cả gói tin quảng bá BLE (không lọc UUID)
    central.start_scan(ScanFilter::default()).await?;
    tokio::time::sleep(Duration::from_secs(secs)).await;
    central.stop_scan().await?;

    // 3. Lấy danh sách toàn bộ thiết bị (Peripherals) vừa thu thập được
    let peripherals = central.peripherals().await?;
    let mut rows = Vec::new();

    for p in peripherals {
        // Đọc metadata (tên, MAC, RSSI, danh sách service quảng bá)
        if let Some(props) = p.properties().await? {
            let name = props
                .local_name
                .unwrap_or_else(|| "(Khong ten)".into());
            let rssi = props.rssi.unwrap_or(-100);

            rows.push(BleDeviceRow {
                name,
                address: props.address.to_string(),
                rssi,
                service_count: props.services.len(),
            });
        }
    }

    // 4. Sắp xếp theo tín hiệu RSSI mạnh nhất (gần PC nhất) lên đầu
    rows.sort_by(|a, b| b.rssi.cmp(&a.rssi));

    if rows.is_empty() {
        println!("Khong tim thay thiet bi BLE nao xung quanh.");
        return Ok(());
    }

    println!("\nTim thay {} thiet bi BLE:\n", rows.len());
    println!(
        "{:<24} | {:<17} | {:>8} | {:<18} | Services",
        "Ten thiet bi", "Dia chi MAC", "RSSI", "Tin hieu"
    );
    println!("{}", "-".repeat(86));

    for r in rows {
        // Cắt gọn tên nếu quá 24 ký tự để bảng thẳng hàng
        let short_name: String = r.name.chars().take(24).collect();
        println!(
            "{:<24} | {:<17} | {:>4} dBm | {:<18} | {}",
            short_name,
            r.address,
            r.rssi,
            rssi_bars(r.rssi),
            r.service_count
        );
    }

    Ok(())
}

// --- 4. HÀM MAIN ĐIỀU PHỐI LỆNH ---

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("scan") => {
            let secs = args
                .get(2)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(5);
            scan_ble(secs).await?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'.");
            eprintln!("Cach dung: cargo run -- scan [so_giay]");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra
// (Đảm bảo đã bật Bluetooth trên Windows trước khi chạy).

// PowerShell


// # Quét thiết bị BLE xung quanh trong 5 giây
// cargo run -- scan 5
// Bảng kết quả sẽ liệt kê các thiết bị BLE quanh bạn (tai nghe, chuột/bàn phím Bluetooth, đồng hồ thông minh, điện thoại, mạch ESP32...) sắp xếp theo khoảng cách từ gần nhất đến xa nhất.
