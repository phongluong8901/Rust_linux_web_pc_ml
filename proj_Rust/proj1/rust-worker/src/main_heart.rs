
// Bước 1: Kết nối Reverse WebSocket đầu tiên
// Để test độc lập ngay trên máy bạn không cần phụ thuộc server ngoài, ta tạo một file src/bin/master.rs (20 dòng) đóng vai máy chủ điều khiển, và src/main.rs (18 dòng) đóng vai Worker chủ động kết nối tới.

// use futures_util::{SinkExt, StreamExt}; //Tương tự Master, cấp hàm .send() và .next() cho đường ống WebSocket của Worker.
// use tokio_tungstenite::connect_async; //Nạp hàm chủ động gọi kết nối WebSocket tới địa chỉ của Master (đóng vai Client).
// use tokio_tungstenite::tungstenite::Message; //Nạp kiểu gói tin Message của WebSocket.

// #[tokio::main]
// async fn main() {
//     let url = "ws://127.0.0.1:18090"; //Lưu địa chỉ WebSocket của Master (ws:// là giao thức WebSocket không mã hóa dùng chạy local; chạy qua internet sau này sẽ đổi thành wss://).
//     println!("[Worker] Đang kết nối tới {}...", url);

//     // 1. Worker chủ động gọi ngược (Reverse) tới Master
//     //connect_async(url).await: Chủ động mở kết nối tới Master và thực hiện bắt tay WebSocket.
//     //.expect(...): Mở hộp kết quả — nếu chưa bật Master thì dừng chương trình và báo đúng câu tiếng Việt này.
//     //let (mut ws, _): Hàm trả về một cặp 2 giá trị (đường_ống_ws, thông_tin_http_response). Ta chỉ lấy mut ws để chat, còn dấu gạch dưới _ nghĩa là "bỏ qua giá trị thứ hai, không cần lưu biến".
//     let (mut ws, _) = connect_async(url).await.expect("Không kết nối được tới Master");
//     println!("[Worker] Kết nối thành công!");

//     // 2. Gửi gói tin chào hỏi đầu tiên
//     ws.send(Message::Text("Xin chào Master, Worker đã online!".into())).await.unwrap();

//     // 3. Chờ Master phản hồi
//     if let Some(Ok(reply)) = ws.next().await {
//         println!("[Worker nhận từ Master]: {}", reply);
//     }
// }

// --- version buoc 2
// use futures_util::{SinkExt, StreamExt};
// use rust_worker::protocol::Packet;
// use tokio_tungstenite::connect_async;
// use tokio_tungstenite::tungstenite::Message;

// #[tokio::main]
// async fn main() {
//     //Worker chủ động mở kết nối WebSocket tới Master, lấy đường ống ws và bỏ qua phần header phản hồi (_).
//     let (mut ws, _) = connect_async("ws://127.0.0.1:18090")
//         .await
//         .expect("Không kết nối được tới Master");

//     // 1. Tạo gói tin đăng ký định danh của Worker
//     let reg = Packet::Register {
//         worker_id: "worker-win-01".into(),
//         os: std::env::consts::OS.into(), // Tự lấy tên OS ("windows" hoặc "linux")
//     };

//     // 2. Biến enum Rust thành chuỗi JSON và gửi đi
//     let json = serde_json::to_string(&reg).unwrap();
//     println!("[Worker] Gửi JSON: {}", json);
//     //Gửi gói tin đăng ký lên cho Master.
//     ws.send(Message::Text(json.into())).await.unwrap();

//     // 3. Nhận lệnh JSON từ Master và giải mã ngược lại thành kiểu Packet
//     if let Some(Ok(Message::Text(text))) = ws.next().await {
//         if let Ok(Packet::ExecTask { task_id, cmd, args }) = serde_json::from_str(&text) {
//             println!("[Worker] Nhận lệnh [{}]: chạy '{}' với tham số {:?}", task_id, cmd, args);
//         }
//     }
// }

//cargo run --bin master
//cargo run --bin rust-worker

//-- b 3
// Đúng rồi, sang Bước 3: Vừa bắn Heartbeat định kỳ mỗi 3 giây, vừa trực nhận lệnh từ Master song song qua tokio::select!.

// Nếu dùng sleep(3s) thông thường, Worker sẽ bị "đơ" suốt 3 giây đó và không nhận được lệnh khẩn cấp từ Master. Ta kết hợp tokio::time::interval với tokio::select! để Worker vừa giữ nhịp báo sống liên tục, vừa phản hồi lệnh ngay tức thì.

use futures_util::{SinkExt, StreamExt};
use rust_worker::protocol::Packet;
use std::time::Duration;
use tokio::time::interval; // [MỚI] Đồng hồ bấm nhịp bất đồng bộ
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[tokio::main]
async fn main() {
    let worker_id = "worker-win-01";
    let (mut ws, _) = connect_async("ws://127.0.0.1:18090")
        .await
        .expect("Không kết nối được tới Master");

    // 1. Gửi gói báo danh ngay khi vừa thông kết nối
    let reg = Packet::Register {
        worker_id: worker_id.into(),
        os: std::env::consts::OS.into(),
    };
    ws.send(Message::Text(serde_json::to_string(&reg).unwrap().into()))
        .await
        .unwrap();

    // 2. Tạo đồng hồ bấm nhịp mỗi 3 giây
    let mut nhip_tim = interval(Duration::from_secs(3));

    // 3. Vòng lặp chạy song song: vừa đập nhịp tim, vừa trực nhận lệnh từ Master
    loop {
        tokio::select! {
            // Nhánh 1: Đến hẹn 3 giây -> bắn gói Heartbeat lên Master
            _ = nhip_tim.tick() => {
                let hb = Packet::Heartbeat {
                    worker_id: worker_id.into(),
                    ram_used_mb: 128, // Tạm giả lập, Bước 5 sẽ lấy số thật từ sysinfo
                };
                let json = serde_json::to_string(&hb).unwrap();
                if ws.send(Message::Text(json.into())).await.is_err() {
                    println!("[Worker] Mất kết nối tới Master!");
                    break;
                }
                println!("[Worker] Đã gửi Heartbeat...");
            }

            // Nhánh 2: Có gói tin từ Master đẩy xuống
            msg = ws.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(Packet::ExecTask { task_id, cmd, args }) = serde_json::from_str(&text) {
                            println!("[Worker] Nhận lệnh [{}]: '{}' {:?}", task_id, cmd, args);
                        }
                    }
                    Some(Ok(_)) => {} // Bỏ qua gói Ping/Pong kỹ thuật của WebSocket
                    _ => {
                        println!("[Worker] Master đã đóng kết nối!");
                        break;
                    }
                }
            }
        }
    }
}