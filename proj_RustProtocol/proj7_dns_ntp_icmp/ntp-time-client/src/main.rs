// Sang Bước 2 (bước cuối của ntp-time-client): nâng cấp thành Multi-Server NTP Sampler — truy vấn song song nhiều máy chủ NTP cùng lúc (time.cloudflare.com, time.google.com, pool.ntp.org), áp dụng nguyên lý Clock Filter của NTP (chọn mẫu có Round-Trip Delay nhỏ nhất vì ít chịu nhiễu bất đối xứng mạng nhất) và in bảng so sánh.

use byteorder::{BigEndian, ByteOrder};
use std::env;
use std::error::Error;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::UdpSocket;

const NTP_UNIX_OFFSET: u64 = 2_208_988_800;
const NTP_PACKET_SIZE: usize = 48;

// [M] Danh sách các máy chủ NTP mặc định để lấy mẫu song song
const DEFAULT_SERVERS: [&str; 3] = [ // [M]
    "time.cloudflare.com:123", // [M]
    "time.google.com:123",     // [M]
    "pool.ntp.org:123",        // [M]
]; // [M]

#[derive(Debug, Clone, Copy)]
struct NtpTimestamp {
    seconds: u32,
    fraction: u32,
}

impl NtpTimestamp {
    fn now() -> Self {
        let dur = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("Dong ho he thong truoc nam 1970");
        let secs = dur.as_secs() + NTP_UNIX_OFFSET;
        let frac = ((dur.subsec_nanos() as u64) << 32) / 1_000_000_000;
        Self {
            seconds: secs as u32,
            fraction: frac as u32,
        }
    }

    fn from_bytes(buf: &[u8]) -> Self {
        Self {
            seconds: BigEndian::read_u32(&buf[0..4]),
            fraction: BigEndian::read_u32(&buf[4..8]),
        }
    }

    fn write_bytes(&self, buf: &mut [u8]) {
        BigEndian::write_u32(&mut buf[0..4], self.seconds);
        BigEndian::write_u32(&mut buf[4..8], self.fraction);
    }

    fn to_unix_f64(self) -> f64 {
        let unix_secs = (self.seconds as i64) - (NTP_UNIX_OFFSET as i64);
        let frac_secs = (self.fraction as f64) / (u32::MAX as f64 + 1.0);
        (unix_secs as f64) + frac_secs
    }
}

// [M] Cấu trúc lưu kết quả đo của 1 máy chủ NTP để so sánh và lọc nhiễu
#[derive(Debug, Clone)]
struct NtpSample { // [M]
    server: String,      // [M]
    stratum: u8,         // [M]
    delay_ms: f64,       // [M] Độ trễ khứ hồi (delta)
    offset_ms: f64,      // [M] Độ lệch đồng hồ (theta)
    corrected_unix: f64, // [M] Thời gian chuẩn sau khi bù offset
} // [M]

fn format_utc(unix_ts: f64) -> String {
    let total_secs = unix_ts.floor() as i64;
    let millis = ((unix_ts - unix_ts.floor()) * 1000.0).round() as u32;

    let days = total_secs.div_euclid(86_400);
    let rem = total_secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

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

// [M] Trả về Result<NtpSample, ...> thay vì in trực tiếp để gom kết quả từ nhiều server
async fn query_ntp(server: &str) -> Result<NtpSample, Box<dyn Error + Send + Sync>> { // [M]
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    socket.connect(server).await?;

    let mut req = [0u8; NTP_PACKET_SIZE];
    req[0] = (0 << 6) | (4 << 3) | 3; // LI=0, VN=4, Mode=3 (Client)

    let t1 = NtpTimestamp::now();
    t1.write_bytes(&mut req[40..48]);
    socket.send(&req).await?;

    let mut resp = [0u8; NTP_PACKET_SIZE];
    let n = tokio::time::timeout(Duration::from_secs(3), socket.recv(&mut resp))
        .await
        .map_err(|_| format!("Timeout khi cho phan hoi tu {server}"))??;

    let t4 = NtpTimestamp::now();

    if n < NTP_PACKET_SIZE {
        return Err(format!("Goi NTP phan hoi qua ngan: {n} byte").into());
    }

    let stratum = resp[1];
    let t2 = NtpTimestamp::from_bytes(&resp[32..40]);
    let t3 = NtpTimestamp::from_bytes(&resp[40..48]);

    let t1_s = t1.to_unix_f64();
    let t2_s = t2.to_unix_f64();
    let t3_s = t3.to_unix_f64();
    let t4_s = t4.to_unix_f64();

    let delay_ms = ((t4_s - t1_s) - (t3_s - t2_s)) * 1000.0;
    let offset_ms = (((t2_s - t1_s) + (t3_s - t4_s)) / 2.0) * 1000.0;

    Ok(NtpSample { // [M]
        server: server.to_string(),
        stratum,
        delay_ms,
        offset_ms,
        corrected_unix: t4_s + (offset_ms / 1000.0),
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // [M] Nếu truyền danh sách server qua CLI thì dùng danh sách đó; không thì quét 3 server mặc định
    let servers: Vec<String> = { // [M]
        let args: Vec<String> = env::args().skip(1).collect();
        if args.is_empty() {
            DEFAULT_SERVERS.iter().map(|s| s.to_string()).collect()
        } else {
            args
        }
    };

    println!("[NTPv4 MULTI-SAMPLER] Dang truy van song song {} may chu...\n", servers.len()); // [M]

    // [M] Khởi chạy song song toàn bộ truy vấn UDP bằng tokio::spawn
    let mut handles = Vec::with_capacity(servers.len()); // [M]
    for srv in servers { // [M]
        handles.push((
            srv.clone(),
            tokio::spawn(async move { query_ntp(&srv).await }),
        ));
    } // [M]

    let mut samples = Vec::new(); // [M]
    println!("{:<26} | {:<7} | {:>10} | {:>11}", "SERVER", "STRATUM", "DELAY (ms)", "OFFSET (ms)"); // [M]
    println!("{:-<26}-+-{:-<7}-+-{:-<10}-+-{:-<11}", "", "", "", ""); // [M]

    for (srv, handle) in handles { // [M]
        match handle.await {
            Ok(Ok(sample)) => {
                println!(
                    "{:<26} | {:<7} | {:>10.3} | {:>+11.3}",
                    sample.server, sample.stratum, sample.delay_ms, sample.offset_ms
                );
                samples.push(sample);
            }
            Ok(Err(e)) => eprintln!("{:<26} | LOI: {e}", srv),
            Err(e) => eprintln!("{:<26} | TASK PANIC: {e}", srv),
        }
    }

    // [M] Clock Filter: chọn mẫu có Round-Trip Delay nhỏ nhất làm mốc thời gian tin cậy nhất
    if let Some(best) = samples // [M]
        .iter()
        .min_by(|a, b| a.delay_ms.total_cmp(&b.delay_ms))
    {
        let avg_offset: f64 =
            samples.iter().map(|s| s.offset_ms).sum::<f64>() / (samples.len() as f64);
        println!("\n[KET QUA DONG BO]");
        println!("  May chu tot nhat (min delay) : {} ({:.3} ms)", best.server, best.delay_ms);
        println!("  Gio chuan UTC (theo best)    : {}", format_utc(best.corrected_unix));
        println!("  Clock Offset (best / trung binh): {:+.3} ms / {:+.3} ms", best.offset_ms, avg_offset);
    } else {
        eprintln!("\nKhong nhan duoc phan hoi tu bat ky may chu NTP nao!");
    }

    Ok(())
}


// 2. Chạy và kiểm tra
// # Quét song song 3 máy chủ mặc định (Cloudflare, Google, NTP Pool)
// cargo run

// # Hoặc truyền danh sách máy chủ tùy chọn
// cargo run -- time.cloudflare.com:123 time.windows.com:123
