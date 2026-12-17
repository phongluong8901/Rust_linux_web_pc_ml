use byteorder::{BigEndian, ByteOrder}; // Đọc/ghi u32 Big-Endian trực tiếp từ/vào mảng 48 byte
use std::env; // Đọc địa chỉ máy chủ NTP từ tham số dòng lệnh
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::time::{Duration, SystemTime, UNIX_EPOCH}; // Lấy thời gian hệ thống hiện tại
use tokio::net::UdpSocket; // Socket UDP bất đồng bộ

// Khoảng cách giây giữa kỷ nguyên NTP (1900-01-01) và kỷ nguyên Unix (1970-01-01)
// = 70 năm (gồm 17 năm nhuận) * 86400 giây = 2,208,988,800 giây
const NTP_UNIX_OFFSET: u64 = 2_208_988_800;
const NTP_PACKET_SIZE: usize = 48; // Kích thước chuẩn tối thiểu của 1 gói NTPv4 (không có extension)

// Mốc thời gian NTP 64-bit: 32-bit phần nguyên (giây từ 1900) + 32-bit phần thập phân (1 / 2^32 giây)
#[derive(Debug, Clone, Copy)]
struct NtpTimestamp {
    seconds: u32,
    fraction: u32,
}

impl NtpTimestamp {
    // Lấy thời gian hệ thống hiện tại (UTC) và quy đổi sang NtpTimestamp
    fn now() -> Self {
        let dur = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("Dong ho he thong truoc nam 1970");
        let secs = dur.as_secs() + NTP_UNIX_OFFSET;
        // Quy đổi nanosecond (0..10^9) sang phần thập phân 32-bit (0..2^32)
        let frac = ((dur.subsec_nanos() as u64) << 32) / 1_000_000_000;
        Self {
            seconds: secs as u32,
            fraction: frac as u32,
        }
    }

    // Đọc 8 byte Big-Endian tại vị trí offset trong gói tin NTP
    fn from_bytes(buf: &[u8]) -> Self {
        Self {
            seconds: BigEndian::read_u32(&buf[0..4]),
            fraction: BigEndian::read_u32(&buf[4..8]),
        }
    }

    // Ghi 8 byte Big-Endian vào mảng đích
    fn write_bytes(&self, buf: &mut [u8]) {
        BigEndian::write_u32(&mut buf[0..4], self.seconds);
        BigEndian::write_u32(&mut buf[4..8], self.fraction);
    }

    // Chuyển sang số giây thực (f64) tính từ Unix Epoch (1970-01-01) để tính toán Delay & Offset
    fn to_unix_f64(self) -> f64 {
        let unix_secs = (self.seconds as i64) - (NTP_UNIX_OFFSET as i64);
        let frac_secs = (self.fraction as f64) / (u32::MAX as f64 + 1.0);
        (unix_secs as f64) + frac_secs
    }
}

// Định dạng Unix timestamp (f64) sang chuỗi "YYYY-MM-DD HH:MM:SS.mmm UTC" không cần crate ngoài
fn format_utc(unix_ts: f64) -> String {
    let total_secs = unix_ts.floor() as i64;
    let millis = ((unix_ts - unix_ts.floor()) * 1000.0).round() as u32;

    let days = total_secs.div_euclid(86_400);
    let rem = total_secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    // Thuật toán Howard Hinnant đổi số ngày từ 1970-01-01 sang (năm, tháng, ngày) dương lịch
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}:{sec:02}.{millis:03} UTC")
}

// Gửi 1 gói truy vấn NTPv4 tới máy chủ đích và phân tích kết quả
async fn query_ntp(server: &str) -> Result<(), Box<dyn Error>> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    socket.connect(server).await?;

    // 1. Tạo gói NTPv4 Request 48 byte
    let mut req = [0u8; NTP_PACKET_SIZE];
    // Byte 0: LI=0 (2 bit) | VN=4 (3 bit: NTPv4) | Mode=3 (3 bit: Client) => 0b00_100_011 = 0x23
    req[0] = (0 << 6) | (4 << 3) | 3;

    // Ghi mốc T1 (thời điểm gửi đi) vào trường Transmit Timestamp (byte 40..48)
    let t1 = NtpTimestamp::now();
    t1.write_bytes(&mut req[40..48]);

    socket.send(&req).await?;

    // 2. Chờ nhận gói phản hồi 48 byte từ NTP Server (timeout 3 giây)
    let mut resp = [0u8; NTP_PACKET_SIZE];
    let n = tokio::time::timeout(Duration::from_secs(3), socket.recv(&mut resp))
        .await
        .map_err(|_| format!("Timeout khi cho phan hoi tu {server}"))??;

    // Ghi nhận ngay mốc T4 (thời điểm nhận được phản hồi)
    let t4 = NtpTimestamp::now();

    if n < NTP_PACKET_SIZE {
        return Err(format!("Goi NTP phan hoi qua ngan: {n} byte").into());
    }

    // 3. Giải mã Header và các mốc thời gian từ Server
    let li = (resp[0] >> 6) & 0x03;
    let vn = (resp[0] >> 3) & 0x07;
    let mode = resp[0] & 0x07;
    let stratum = resp[1]; // Stratum 1 = đồng hồ nguyên tử/GPS, Stratum 2..15 = đồng bộ qua tầng trên

    let t2 = NtpTimestamp::from_bytes(&resp[32..40]); // Receive Timestamp (Server nhận gói)
    let t3 = NtpTimestamp::from_bytes(&resp[40..48]); // Transmit Timestamp (Server gửi trả)

    // 4. Tính Round-Trip Delay (delta) và Clock Offset (theta) chuẩn RFC 5905
    let t1_s = t1.to_unix_f64();
    let t2_s = t2.to_unix_f64();
    let t3_s = t3.to_unix_f64();
    let t4_s = t4.to_unix_f64();

    // delta = (T4 - T1) - (T3 - T2) : Tổng thời gian đi + về trên mạng (đã trừ thời gian xử lý của Server)
    let delay_ms = ((t4_s - t1_s) - (t3_s - t2_s)) * 1000.0;
    // theta = ((T2 - T1) + (T3 - T4)) / 2 : Độ lệch giữa đồng hồ Server và đồng hồ máy local
    let offset_ms = (((t2_s - t1_s) + (t3_s - t4_s)) / 2.0) * 1000.0;
    let corrected_unix = t4_s + (offset_ms / 1000.0);

    println!("[NTPv4 <- {server}]");
    println!("  Header            : LI={li} | Version={vn} | Mode={mode} | Stratum={stratum}");
    println!("  Gio may local (T4): {}", format_utc(t4_s));
    println!("  Gio chuan NTP     : {}", format_utc(corrected_unix));
    println!("  Round-Trip Delay  : {delay_ms:.3} ms");
    println!("  Clock Offset      : {offset_ms:+.3} ms (duong = may cham hon server, am = may nhanh hon)");

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let server = env::args()
        .nth(1)
        .unwrap_or_else(|| "time.cloudflare.com:123".to_string());

    query_ntp(&server).await
}

// 4. Chạy và kiểm tra trực tiếp với các máy chủ NTP toàn cầu
// # 1. Đồng bộ với Cloudflare NTP
// cargo run

// # 2. Thử với Google NTP và NTP Pool
// cargo run -- time.google.com:123
// cargo run -- pool.ntp.org:123
