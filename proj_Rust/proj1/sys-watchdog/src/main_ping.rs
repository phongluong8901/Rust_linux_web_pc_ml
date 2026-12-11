use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio}; // [MỚI] Stdio dùng để bẻ hướng luồng xuất/nhập
use std::thread;
use std::time::Duration;

fn main() {
    let mut lan_chay = 0;

    // Vòng lặp giám sát vô tận (Watchdog)
    loop {
        lan_chay += 1;
        println!(
            "\n=== [Watchdog] Khởi chạy tiến trình lần thứ #{} ===",
            lan_chay
        );

        // 1. Cấu hình lệnh chạy 4 giây rồi tự thoát (tương thích cả Windows & Linux)
        let mut cmd = if cfg!(target_os = "windows") {
            //cfg!(target_os = "windows"): Hỏi trình biên dịch xem bạn đang build code trên Windows hay không. Trên máy Windows của bạn, cụm này biến thành true ngay lúc biên dịch; còn nếu mang sang Ubuntu/Linux, nó tự biến thành false.
            //Tạo một cấu hình tiến trình mới gọi tới chương trình ping (ping.exe trên Windows).
            //Phải có mut vì ngay dòng dưới ta sẽ nhét thêm tham số vào c.
            let mut c = Command::new("ping");
            //Gắn mảng gồm 3 tham số vào lệnh ping. Ghép lại nó tương đương hệt việc bạn mở PowerShell và gõ:ping -n 4 127.0.0.1
            //"-n": Cờ quy định số lần ping trên Windows.
            //"4": Ping đúng 4 lần (mất khoảng 3–4 giây) rồi tự thoát để Watchdog có cơ hội test tính năng tự khởi động lại.
            //"127.0.0.1": Ping chính máy của bạn (localhost), không cần mạng internet vẫn chạy được.
            c.args(["-n", "4", "127.0.0.1"]);
            c
        } else {
            let mut c = Command::new("ping");
            c.args(["-c", "4", "127.0.0.1"]);
            c
        };

        // 2. Nối ống nghe vào stdout của tiến trình con thay vì để nó tự in bừa ra màn hình
        cmd.stdout(Stdio::piped());

        // 3. Khởi chạy bất đồng bộ (.spawn không đứng chờ lệnh chạy xong)
        let mut child = cmd.spawn().expect("Không khởi chạy được tiến trình con");
        println!("[Watchdog] Tiến trình đang chạy với PID: {}", child.id());

        // 4. Lấy quyền sở hữu đường ống stdout ra khỏi `child` để đọc từng dòng
        if let Some(stdout) = child.stdout.take() {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                if let Ok(text) = line {
                    if !text.trim().is_empty() {
                        println!("  [Log con] {}", text);
                    }
                }
            }
        }

        // 5. Đợi tiến trình con đóng hẳn và lấy mã thoát (exit status)
        let status = child.wait().expect("Lỗi khi chờ tiến trình con");
        println!(
            "[Watchdog] Tiến trình đã dừng ({}). Hồi sinh sau 2 giây...",
            status
        );

        thread::sleep(Duration::from_secs(2));
    }
}

// cmd.stdout(Stdio::piped()): Mặc định tiến trình con sẽ đổ chữ thẳng ra màn hình console của bạn. Stdio::piped() tạo một đường ống kín nối từ stdout của tiến trình con vào thẳng biến trong code Rust để bạn kiểm soát, lọc log hoặc gửi qua mạng.

// cmd.spawn() vs cmd.output(): .spawn() vừa bấm nút chạy xong là trả về ngay một đối tượng Child (giống tay cầm điều khiển từ xa). Nhờ vậy bạn lấy được ngay child.id() (Process ID của Windows/Linux) khi nó đang chạy.

// child.stdout.take(): Thuộc tính stdout bên trong Child là một cái hộp Option<ChildStdout>. Hàm .take() nhấc hẳn giá trị bên trong hộp ra ngoài và để lại None vào chỗ cũ — giúp bạn tách riêng đường ống đọc log ra khỏi biến child mà không bị Rust báo lỗi mượn chồng chéo (borrow checker).

// child.wait(): Thu dọn tiến trình con sau khi nó kết thúc (tránh sinh ra zombie process trên Linux) và trả về mã thoát để Watchdog quyết định hồi sinh.
