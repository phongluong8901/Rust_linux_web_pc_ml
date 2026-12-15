use std::env; // Đọc tham số địa chỉ cổng lắng nghe từ dòng lệnh (mặc định 127.0.0.1:5353)
use std::error::Error; // Kiểu lỗi tổng quát cho các thao tác mạng bất đồng bộ
use std::net::SocketAddr; // Kiểu địa chỉ IP + Port của client gửi truy vấn DNS
use std::sync::Arc; // Chia sẻ an toàn 1 socket UDP duy nhất cho nhiều task Tokio chạy song song
use std::time::{Duration, Instant}; // Đo độ trễ phản hồi từ 1.1.1.1 và giới hạn thời gian chờ (timeout)
use tokio::net::UdpSocket; // Socket UDP bất đồng bộ của Tokio
use tokio::time::timeout; // Ngắt chờ nếu máy chủ DNS upstream không phản hồi kịp

const UPSTREAM_DNS: &str = "1.1.1.1:53"; // Máy chủ DNS sạch của Cloudflare dùng để phân giải tên miền hợp lệ

// Giải mã phần Header (12 byte đầu) và Question của gói tin DNS thô nhận từ UDP
// Trả về: (Transaction ID, Tên miền được hỏi, Mã loại bản ghi QTYPE)
fn parse_dns_question(packet: &[u8]) -> Option<(u16, String, u16)> {
    if packet.len() < 12 {
        return None; // Gói tin DNS chuẩn tối thiểu phải có đủ 12 byte Header
    }

    // 2 byte đầu tiên (big-endian) là Transaction ID dùng để ghép cặp câu hỏi - câu trả lời
    let tx_id = u16::from_be_bytes([packet[0], packet[1]]);

    let mut idx = 12; // Phần Question (QNAME) luôn bắt đầu ngay sau 12 byte Header
    let mut labels: Vec<String> = Vec::new(); // Danh sách các nhãn tạo nên tên miền (vd: ["www", "google", "com"])

    loop {
        if idx >= packet.len() {
            return None; // Gói tin bị cắt cụt bất thường trước khi gặp byte kết thúc 0x00
        }
        let len = packet[idx] as usize; // Byte độ dài của nhãn tiếp theo trong tên miền
        if len == 0 {
            idx += 1; // Gặp byte 0x00 đánh dấu kết thúc chuỗi tên miền QNAME
            break;
        }
        if (len & 0xC0) != 0 {
            return None; // Bỏ qua con trỏ nén tên miền (0xC0) không hợp lệ ở phần câu hỏi đầu tiên
        }
        idx += 1; // Dịch con trỏ sang byte ký tự đầu tiên của nhãn
        if idx + len > packet.len() {
            return None; // Độ dài nhãn vượt quá kích thước thực tế của gói UDP
        }
        let label = String::from_utf8_lossy(&packet[idx..idx + len]).to_ascii_lowercase(); // Đọc nhãn và chuẩn hóa chữ thường
        labels.push(label); // Lưu nhãn vào danh sách
        idx += len; // Nhảy con trỏ sang byte độ dài của nhãn kế tiếp
    }

    if idx + 4 > packet.len() {
        return None; // Thiếu 4 byte cuối phần Question (2 byte QTYPE + 2 byte QCLASS)
    }
    let qtype = u16::from_be_bytes([packet[idx], packet[idx + 1]]); // Đọc loại bản ghi DNS (1 = A, 28 = AAAA...)
    Some((tx_id, labels.join("."), qtype)) // Ghép các nhãn bằng dấu '.' thành tên miền hoàn chỉnh
}

// Chuyển mã số QTYPE sang tên bản ghi DNS dễ đọc trên Terminal
fn qtype_name(qtype: u16) -> &'static str {
    match qtype {
        1 => "A",       // Địa chỉ IPv4
        28 => "AAAA",   // Địa chỉ IPv6
        5 => "CNAME",   // Tên miền bí danh (Alias)
        15 => "MX",     // Máy chủ nhận email
        16 => "TXT",    // Bản ghi văn bản xác thực
        65 => "HTTPS",  // Bản ghi dịch vụ HTTPS/SVCB trình duyệt hiện đại hay hỏi
        _ => "OTHER",   // Các loại bản ghi ít gặp khác
    }
}

// Chuyển tiếp nguyên vẹn gói tin truy vấn DNS lên 1.1.1.1:53 và nhận gói phản hồi
async fn forward_to_upstream(
    query: &[u8],
    upstream: &str,
) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>> {
    let sock = UdpSocket::bind("0.0.0.0:0").await?; // Mở một cổng UDP tạm thời (ephemeral port) để giao tiếp với 1.1.1.1
    sock.send_to(query, upstream).await?; // Gửi toàn bộ byte truy vấn DNS thô lên 1.1.1.1:53

    let mut resp_buf = [0_u8; 4096]; // Bộ đệm 4KB đủ chứa cả các gói tin DNS mở rộng (EDNS0)
    let (len, _) = timeout(Duration::from_secs(3), sock.recv_from(&mut resp_buf)).await??; // Chờ tối đa 3 giây nhận phản hồi
    Ok(resp_buf[..len].to_vec()) // Trả về đúng phần dữ liệu phản hồi từ upstream
}

// Xử lý trọn vẹn 1 yêu cầu DNS từ lúc nhận đến lúc trả kết quả cho client
async fn handle_dns_request(server_sock: Arc<UdpSocket>, client_addr: SocketAddr, query: Vec<u8>) {
    let started = Instant::now(); // Bấm giờ đo thời gian phân giải tên miền

    let Some((tx_id, domain, qtype)) = parse_dns_question(&query) else {
        return; // Bỏ qua nếu nhận phải gói UDP rác không đúng định dạng DNS
    };

    match forward_to_upstream(&query, UPSTREAM_DNS).await {
        Ok(response) => {
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0; // Tính độ trễ (ms)
            println!(
                "[FORWARD] {:<6} | {:<34} | ID: 0x{:04x} | {} -> {} ({:.1} ms)",
                qtype_name(qtype),
                domain,
                tx_id,
                client_addr,
                UPSTREAM_DNS,
                elapsed_ms
            );
            let _ = server_sock.send_to(&response, client_addr).await; // Gửi trả gói phản hồi DNS về đúng client đã hỏi
        }
        Err(e) => {
            eprintln!("[ERROR] Loi chuyen tiep '{domain}' toi {UPSTREAM_DNS}: {e}"); // Báo lỗi nếu mất mạng hoặc timeout
        }
    }
}

#[tokio::main] // Macro khởi tạo runtime bất đồng bộ Tokio
async fn main() -> Result<(), Box<dyn Error>> {
    // Mặc định chạy trên cổng 5353 (không cần quyền Administrator để thử nghiệm);
    // truyền `127.0.0.1:53` trong PowerShell Admin nếu muốn dùng làm DNS chính cho toàn Windows
    let bind_addr = env::args().nth(1).unwrap_or_else(|| "127.0.0.1:10553".to_string()); // [M] Tránh cổng mDNS 5353 của Windows

    let socket = Arc::new(UdpSocket::bind(&bind_addr).await?);
    println!("[MINI-PIHOLE] DNS Server dang chay tai udp://{bind_addr}");
    println!("[MINI-PIHOLE] Upstream DNS: {UPSTREAM_DNS}");
    println!("[MINI-PIHOLE] Thu nghiem: nslookup -port=10553 rust-lang.org 127.0.0.1\n"); // [M]


    let mut buf = [0_u8; 4096]; // Bộ đệm nhận gói tin UDP gửi đến

    loop {
        let (len, client_addr) = socket.recv_from(&mut buf).await?; // Chờ nhận gói truy vấn DNS từ client
        let packet = buf[..len].to_vec(); // Sao chép đúng số byte nhận được sang Vec sở hữu riêng
        let sock_clone = Arc::clone(&socket); // Nhân bản con trỏ Arc trỏ tới socket chính

        // Tạo task Tokio độc lập xử lý gói tin này để không làm nghẽn các truy vấn tiếp theo
        tokio::spawn(async move {
            handle_dns_request(sock_clone, client_addr, packet).await;
        });
    }
}

// 4. Chạy và kiểm tra
// Khởi chạy mini-pihole ở Terminal 1:
// cargo run
// Mở một cửa sổ PowerShell thứ 2 và gửi truy vấn DNS trực tiếp tới 127.0.0.1 cổng 5353:
// nslookup -port=5353 rust-lang.org 127.0.0.1
// nslookup -port=5353 github.com 127.0.0.1
// Terminal 1 sẽ in ra tên miền rust-lang.org, github.com, loại bản ghi A / AAAA và độ trễ chuyển tiếp lên 1.1.1.1:53.
