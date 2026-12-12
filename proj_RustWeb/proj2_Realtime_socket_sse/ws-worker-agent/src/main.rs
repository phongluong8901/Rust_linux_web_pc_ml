// Sang Bước 3: Thực thi lệnh hệ điều hành bằng tokio::process::Command (có timeout 5 giây) và gửi kết quả stdout/stderr ngược về Hub.

// Không cần sửa Cargo.toml vì tokio đã bật features = ["full"] (có sẵn tokio::process). Dùng thêm kill_on_drop(true) để khi quá 5 giây, Tokio hủy luôn tiến trình con thay vì để chạy ngầm. Cách truyền thẳng chuỗi lệnh vào shell chỉ phù hợp khi thử nghiệm cục bộ; khi đưa vào dùng thật nên giới hạn theo danh sách lệnh cho phép.
use futures_util::{Sink, SinkExt, StreamExt}; // [M] Thêm trait Sink cho hàm gửi gói JSON dùng chung
use serde::Serialize; // [M] Derive Serialize cho enum WorkerPacket
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::time::{self, MissedTickBehavior};
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[derive(Serialize)] // [M] Cho phép serde_json biến WorkerPacket thành JSON
#[serde(tag = "type", rename_all = "snake_case")] // [M] Tự gắn trường "type" phân biệt loại sự kiện
enum WorkerPacket { // [M] Chuẩn hóa mọi gói tin Worker gửi lên Hub
    Register { worker_id: String }, // [M] Gói chào danh tính ngay sau khi bắt tay WS
    Heartbeat { seq: u64, uptime_s: u64 }, // [M] Gói nhịp tim định kỳ kèm số thứ tự và uptime
    TaskOutput { // [M] Gói kết quả chạy lệnh OS có cấu trúc rõ ràng
        command: String, // [M] Lệnh gốc nhận từ Hub
        exit_code: i32, // [M] Mã thoát tiến trình (-1 nếu lỗi hoặc timeout)
        stdout: String, // [M] Đầu ra chuẩn của lệnh
        stderr: String, // [M] Đầu ra lỗi của lệnh
        timed_out: bool, // [M] Đánh dấu lệnh có bị ngắt do quá 5s hay không
    },
}

async fn send_packet<S>(write: &mut S, packet: &WorkerPacket) -> Result<(), S::Error> // [M] Gửi 1 gói JSON qua đầu ghi WS
where
    S: Sink<Message> + Unpin, // [M] Yêu cầu đầu ghi hỗ trợ gửi Message và Unpin
{
    let payload = serde_json::to_string(packet).unwrap_or_default(); // [M] Chuyển gói tin thành chuỗi JSON
    write.send(Message::Text(payload.into())).await // [M] Đẩy chuỗi JSON thành Text frame
}

async fn run_command(raw_cmd: &str) -> WorkerPacket { // [M] Trả về WorkerPacket thay vì chuỗi rời rạc
    let trimmed = raw_cmd.trim();
    if trimmed.is_empty() {
        return WorkerPacket::TaskOutput { // [M] Đóng gói lỗi khi lệnh rỗng
            command: trimmed.to_string(),
            exit_code: -1,
            stdout: String::new(),
            stderr: "lenh rong".to_string(),
            timed_out: false,
        };
    }

    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("cmd");
        c.args(["/C", trimmed]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", trimmed]);
        c
    };
    cmd.kill_on_drop(true);

    match time::timeout(Duration::from_secs(5), cmd.output()).await {
        Ok(Ok(out)) => WorkerPacket::TaskOutput { // [M] Đóng gói stdout, stderr và mã thoát
            command: trimmed.to_string(),
            exit_code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).trim().to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            timed_out: false,
        },
        Ok(Err(e)) => WorkerPacket::TaskOutput { // [M] Đóng gói lỗi không khởi chạy được shell
            command: trimmed.to_string(),
            exit_code: -1,
            stdout: String::new(),
            stderr: e.to_string(),
            timed_out: false,
        },
        Err(_) => WorkerPacket::TaskOutput { // [M] Đóng gói trạng thái quá thời hạn 5 giây
            command: trimmed.to_string(),
            exit_code: -1,
            stdout: String::new(),
            stderr: "exec timeout (>5s)".to_string(),
            timed_out: true,
        },
    }
}

async fn run_session(url: &str, worker_id: &str) -> String { // [M] Tách 1 phiên kết nối và trả về lý do khi rớt mạng
    let (ws_stream, _) = match connect_async(url).await { // [M] Thay expect() bằng match để không panic khi gặp 10061
        Ok(pair) => pair, // [M] Bắt tay thành công với Hub
        Err(e) => return format!("khong ket noi duoc: {}", e), // [M] Trả lỗi để vòng ngoài hẹn giờ thử lại
    };

    println!("[Worker] Da ket noi thanh cong toi Hub!");
    let (mut write, mut read) = ws_stream.split();

    let reg = WorkerPacket::Register { // [M] Tạo gói tin đăng ký danh tính Worker
        worker_id: worker_id.to_string(),
    };
    if let Err(e) = send_packet(&mut write, &reg).await { // [M] Gửi gói register ngay khi thông kênh
        return format!("gui register that bai: {}", e);
    }

    let started_at = Instant::now();
    let mut seq: u64 = 0;
    let mut heartbeat = time::interval(Duration::from_secs(5));
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            msg_opt = read.next() => {
                match msg_opt {
                    Some(Ok(Message::Text(text))) => {
                        println!("[Worker] Nhan lenh tu Hub: {}", text);
                        let result = run_command(text.as_str()).await;
                        if send_packet(&mut write, &result).await.is_err() { // [M] Gửi gói JSON task_output về Hub
                            return "mat ket noi khi gui ket qua".to_string(); // [M] Thoát phiên để vòng ngoài nối lại
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        return "Hub da dong ket noi".to_string(); // [M] Trả lý do thay vì dừng hẳn tiến trình
                    }
                    Some(Err(e)) => {
                        return format!("loi mang: {}", e); // [M] Bắt gọn lỗi 10054 để tự kết nối lại
                    }
                    _ => {}
                }
            }
            _ = heartbeat.tick() => {
                seq += 1;
                let hb = WorkerPacket::Heartbeat { // [M] Đóng gói nhịp tim thành JSON
                    seq,
                    uptime_s: started_at.elapsed().as_secs(),
                };
                if send_packet(&mut write, &hb).await.is_err() { // [M] Đẩy heartbeat JSON lên Hub
                    return "mat ket noi khi gui heartbeat".to_string(); // [M] Thoát phiên để tự nối lại
                }
                println!("[Worker] Da gui heartbeat #{}", seq);
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let worker_id = "rust-worker-01"; // [M] Tách riêng ID dùng cho cả URL và gói Register
    let url = format!("ws://127.0.0.1:3000/ws/{}", worker_id); // [M] Tạo URL WebSocket từ worker_id
    let mut backoff_secs: u64 = 1; // [M] Khoảng chờ thử lại ban đầu là 1 giây
    let max_backoff_secs: u64 = 30; // [M] Giới hạn trần chờ tối đa 30 giây

    loop { // [M] Vòng lặp tự kết nối lại liên tục khi Hub tắt hoặc rớt mạng
        println!("[Worker] Dang ket noi toi {}...", url);
        let session_start = Instant::now(); // [M] Đo thời lượng sống của phiên kết nối
        let reason = run_session(&url, worker_id).await; // [M] Chạy 1 phiên cho tới khi mất kết nối
        if session_start.elapsed() >= Duration::from_secs(10) { // [M] Nếu phiên đã ổn định từ 10s trở lên
            backoff_secs = 1; // [M] Đặt lại độ trễ về 1s cho lần rớt kế tiếp
        }
        println!("[Worker] Mat ket noi ({}). Thu lai sau {}s...", reason, backoff_secs); // [M] In lý do và lịch thử lại
        time::sleep(Duration::from_secs(backoff_secs)).await; // [M] Chờ theo Exponential Backoff
        backoff_secs = (backoff_secs * 2).min(max_backoff_secs); // [M] Tăng gấp đôi mỗi lần lỗi: 1 -> 2 -> 4 -> 8 -> 16 -> 30s
    }
}

// 2. Chạy và kiểm tra lệnh thật + Timeout
// Giữ Terminal 1 chạy ws-control-hub và Terminal 2 chạy curl.exe -N [http://127.0.0.1:3000/events](http://127.0.0.1:3000/events).

// Terminal 3 (chạy lại ws-worker-agent):

// PowerShell


// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj2_realtime\ws-worker-agent
// cargo run
// Terminal 4 (gửi thử 1 lệnh nhanh và 1 lệnh kéo dài ~9 giây để kích hoạt timeout):

// PowerShell


// # 1. Lệnh trả kết quả ngay
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/workers/rust-worker-01/command" -Method Post -ContentType "application/json" -Body '{"command": "whoami"}'

// # 2. Lệnh chạy lâu hơn 5s -> bị cắt và trả exec timeout (>5s)
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/workers/rust-worker-01/command" -Method Post -ContentType "application/json" -Body '{"command": "ping -n 10 127.0.0.1"}'
// Bên Terminal 2 (GET /events) sẽ hiện dòng exit=0 stdout="..." cho lệnh whoami và sau khoảng 5 giây hiện exec timeout (>5s): ping -n 10 127.0.0.1
