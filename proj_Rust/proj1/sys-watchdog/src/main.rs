// Sang Bước 5 (Bước cuối Project 3): Ghép cả 4 mảnh thành Process Watchdog & Live-Reload hoàn chỉnh.

// Ở bước này, ta ráp đúng 4 mảnh bạn đã chạy ở Bước 1–4 lại với nhau:

// Mảnh 1 & 2 (Command + spawn): Chạy tiến trình nền (ping -t chạy liên tục) và đọc log từng dòng trên một thread phụ.

// Mảnh 3 (notify): Canh thư mục src/ — hễ bạn bấm Ctrl + S lưu file, Watchdog lập tức giết tiến trình cũ (child.kill()) và bật tiến trình mới.

// Mảnh 4 (sysinfo): Cứ mỗi 3 giây lại đo lượng RAM thực tế mà tiến trình con đang chiếm.

use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;
use sysinfo::{Pid, System};

fn main() {
    // [MẢNH 3 - notify]: Bật camera giám sát thư mục `src`
    let (tx, rx) = channel();
    let mut watcher =
        RecommendedWatcher::new(tx, Config::default()).expect("Không khởi tạo được watcher");
    watcher
        .watch(Path::new("src"), RecursiveMode::Recursive)
        .expect("Không theo dõi được thư mục src");

    // [MẢNH 4 - sysinfo]: Khởi tạo bộ đo tài nguyên OS
    let mut sys = System::new_all();
    let mut lan_chay = 0;

    // Vòng lặp ngoài: Mỗi vòng là một lần khởi chạy mới của tiến trình con
    loop {
        lan_chay += 1;
        println!("\n==================================================");
        println!(
            "[Watchdog] Khởi chạy lần #{} (Lưu file trong src/ để Live-Reload)",
            lan_chay
        );

        // [MẢNH 1 - Command]: Chạy ping liên tục (-t trên Windows) để giả lập một service chạy ngầm
        let mut cmd = if cfg!(target_os = "windows") {
            let mut c = Command::new("ping");
            c.args(["-t", "127.0.0.1"]);
            c
        } else {
            let mut c = Command::new("ping");
            c.args(["127.0.0.1"]);
            c
        };

        // [MẢNH 2 - spawn & piped]: Đẩy việc đọc log sang 1 thread riêng để Watchdog rảnh tay giám sát
        cmd.stdout(Stdio::piped());
        let mut child = cmd.spawn().expect("Không chạy được tiến trình con");
        let raw_pid = child.id();
        println!("[Watchdog] Đang chạy với PID: {}", raw_pid);

        if let Some(stdout) = child.stdout.take() {
            thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines().flatten() {
                    if !line.trim().is_empty() {
                        println!("  [Log PID {}] {}", raw_pid, line);
                    }
                }
            });
        }

        let pid = Pid::from_u32(raw_pid);
        let mut tick = 0;

        // Vòng lặp trong: Kiểm tra sức khỏe tiến trình mỗi 0.5 giây
        loop {
            thread::sleep(Duration::from_millis(500));
            tick += 1;

            // 1. Kiểm tra kênh `notify` xem có file nào vừa bị sửa không (không đứng chờ)
            let mut co_file_doi = false;
            while let Ok(res) = rx.try_recv() {
                if let Ok(event) = res {
                    if event.kind.is_create() || event.kind.is_modify() || event.kind.is_remove() {
                        co_file_doi = true;
                    }
                }
            }

            if co_file_doi {
                println!(
                    "\n[Live-Reload] Phát hiện thay đổi trong src/ -> Khởi động lại PID {}...",
                    raw_pid
                );
                let _ = child.kill(); // Ngắt tiến trình cũ
                let _ = child.wait(); // Thu dọn sạch sẽ tránh zombie process
                break; // Thoát vòng trong -> vòng ngoài tự bật bản mới
            }

            // 2. Kiểm tra xem tiến trình con có bị crash hay bị tắt ngang không
            match child.try_wait() {
                Ok(Some(status)) => {
                    println!(
                        "\n[Crash Alert] Tiến trình PID {} đã chết ({}). Hồi sinh sau 1s...",
                        raw_pid, status
                    );
                    thread::sleep(Duration::from_secs(1));
                    break;
                }
                Ok(None) => {} // Vẫn đang sống khỏe
                Err(e) => {
                    println!("[!] Lỗi kiểm tra tiến trình: {}", e);
                    break;
                }
            }

            // 3. Cứ mỗi 3 giây (6 nhịp x 0.5s) đo RAM thực tế của tiến trình con một lần
            if tick % 6 == 0 {
                sys.refresh_all();
                if let Some(info) = sys.process(pid) {
                    println!(
                        "  [Giám sát PID {}] RAM đang chiếm: {} KB",
                        raw_pid,
                        info.memory() / 1024
                    );
                }
            }
        }
    }
}

// rx.try_recv() (thay cho for res in rx): Ở Bước 3, vòng lặp for đứng chờ chết tại chỗ cho tới khi có file đổi. Ở đây ta dùng .try_recv() (thử ngó vào ống): nếu có sự kiện file thì lấy ra xử lý, còn ống trống thì đi tiếp ngay lập tức để kiểm tra crash và RAM. (Dùng while let để gom sạch 2–3 sự kiện dồn dập khi Windows lưu file một lần).

// child.try_wait() (thay cho child.wait()): wait() bắt chương trình đứng chờ tới khi tiến trình chết hẳn; còn try_wait() chỉ liếc nhanh xem tiến trình còn chạy (Ok(None)) hay đã tắt (Ok(Some(status))).
