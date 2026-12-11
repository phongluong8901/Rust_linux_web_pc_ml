// Nhập `Clipboard` từ `arboard` để đọc/ghi dữ liệu văn bản trên khay nhớ tạm (Clipboard) của hệ điều hành.
use arboard::Clipboard;
// Nhập các kiểu và trait của `enigo` để điều khiển chuột, bàn phím và cấu hình đầu vào OS.
use enigo::{Direction, Enigo, Key, Keyboard, Mouse, Settings};
// Nhập hàm `listen` cùng kiểu sự kiện/phím của `rdev` để bắt sự kiện bàn phím & chuột toàn cục.
use rdev::{listen, Event, EventType, Key as RKey};
// Nhập `AtomicBool` và `Ordering` để đồng bộ cờ trạng thái chạy giữa các luồng an toàn.
use std::sync::atomic::{AtomicBool, Ordering};
// Nhập `Arc` để chia sẻ quyền sở hữu cờ điều khiển giữa luồng chính và luồng lắng nghe sự kiện.
use std::sync::Arc;
// Nhập `thread` để tạo luồng mới và tạm dừng luồng.
use std::thread;
// Nhập `Duration` để khai báo khoảng thời gian chờ tính bằng mili-giây.
use std::time::Duration;

// =========================================================================
// KHỐI 1: THỰC THI CHUỖI MACRO KHI NHẬN HOTKEY
// =========================================================================
// Hàm thực thi kịch bản macro mẫu: đọc nội dung Clipboard rồi gõ từng dòng ra vị trí con trỏ.
fn run_clipboard_macro() {
    // Khởi tạo `Clipboard` mới và đọc chuỗi văn bản (`get_text()`) từ bộ nhớ tạm của OS.
    let text = {
        match Clipboard::new().and_then(|mut cb| cb.get_text()) {
            // Nếu đọc thành công và chuỗi không rỗng thì lấy chuỗi `t` để gõ.
            Ok(t) if !t.is_empty() => t,
            // Nếu đọc thành công nhưng clipboard đang rỗng thì báo log và thoát sớm.
            Ok(_) => {
                println!("[Macro] Clipboard dang rong, bo qua.");
                return;
            }
            // Nếu gặp lỗi hệ thống khi truy cập clipboard thì in lỗi ra `stderr` và thoát.
            Err(e) => {
                eprintln!("[Macro] Loi doc clipboard: {}", e);
                return;
            }
        }
    };

    // In độ dài chuỗi ký tự đọc được để xác nhận macro đã nhận dữ liệu.
    println!("[Macro] Kich hoat! Do dai clipboard: {} ky tu.", text.len());

    // Khởi tạo đối tượng điều khiển `Enigo` với cấu hình mặc định (`Settings::default()`).
    let Ok(mut enigo) = Enigo::new(&Settings::default()) else {
        // Nếu OS chặn hoặc không khởi tạo được bộ giả lập input thì báo lỗi và thoát.
        eprintln!("[Macro] Khong khoi tao duoc Enigo.");
        return;
    };

    // Di chuyển chuột tương đối (`Coordinate::Rel`) thêm 5px theo trục X và 5px theo trục Y.
    let _ = enigo.move_mouse(5, 5, enigo::Coordinate::Rel);
    // Nghỉ 50ms để thao tác di chuột và trạng thái focus cửa sổ ổn định.
    thread::sleep(Duration::from_millis(50));

    // Tách nội dung clipboard thành từng dòng (`lines()`) để gõ và xuống dòng tuần tự.
    for line in text.lines() {
        // Giả lập gõ toàn bộ văn bản của dòng hiện tại.
        let _ = enigo.text(line);
        // Giả lập bấm và thả phím `Enter` (`Direction::Click`) sau mỗi dòng.
        let _ = enigo.key(Key::Return, Direction::Click);
        // Nghỉ ngắn 15ms giữa các dòng để ứng dụng đích kịp nhận phím không bị nuốt ký tự.
        thread::sleep(Duration::from_millis(15));
    }

    // In thông báo hoàn tất sau khi gõ hết các dòng trong clipboard.
    println!("[Macro] Da chay xong chuoi thao tac.");
}

// =========================================================================
// KHỐI 2: LẮNG NGHE GLOBAL HOTKEY (F8 = CHẠY MACRO, ESC = THOÁT AN TOÀN)
// =========================================================================
// Điểm vào chính của chương trình `sys-macro`.
fn main() {
    // In hướng dẫn sử dụng phím tắt cho người dùng trên console.
    println!("[sys-macro] Dang chay ngam...");
    // Phím F8 dùng để kích hoạt chạy chuỗi macro từ Clipboard.
    println!("  - Nhan [F8]  : Chay macro go noi dung Clipboard");
    // Phím Esc dùng để thoát chương trình.
    println!("  - Nhan [Esc] : Thoat chuong trinh\n");

    // Tạo cờ nguyên tử `running` giá trị ban đầu `true`, bọc trong `Arc` để chia sẻ cho luồng hook.
    let running = Arc::new(AtomicBool::new(true));
    // Clone `Arc` trỏ tới cùng cờ `running` để dùng bên trong closure của `rdev::listen`.
    let running_cb = Arc::clone(&running);

    // Spawn một luồng riêng vì `rdev::listen` chạy vòng lặp lắng nghe sự kiện OS liên tục.
    let listener_handle = thread::spawn(move || {
        // Định nghĩa closure xử lý mỗi `Event` bàn phím/chuột toàn cục do `rdev` gửi tới.
        let callback = move |event: Event| {
            // So khớp loại sự kiện (`event.event_type`) để lọc đúng phím bấm quan tâm.
            match event.event_type {
                // Khi người dùng nhấn phím `F8`:
                EventType::KeyPress(RKey::F8) => {
                    // Spawn luồng mới chạy `run_clipboard_macro()` để không giữ hook OS bị chậm.
                    thread::spawn(|| {
                        run_clipboard_macro();
                    });
                }
                // Khi người dùng nhấn phím `Escape`:
                EventType::KeyPress(RKey::Escape) => {
                    // In thông báo đang thoát tiến trình.
                    println!("\n[sys-macro] Nhan Esc -> dang thoat...");
                    // Cập nhật cờ `running` thành `false` với ordering `Release`.
                    running_cb.store(false, Ordering::Release);
                    // Thoát ngay tiến trình với mã trạng thái `0` (thành công).
                    std::process::exit(0);
                }
                // Mọi sự kiện phím/chuột khác đều bỏ qua.
                _ => {}
            }
        };

        // Bắt đầu lắng nghe sự kiện toàn cục; nếu trả về `Err` thì in lỗi ra `stderr`.
        if let Err(error) = listen(callback) {
            eprintln!("[rdev] Loi lắng nghe su kien OS: {:?}", error);
        }
    });

    // Vòng lặp giữ luồng `main` sống khi cờ `running` còn `true`.
    while running.load(Ordering::Acquire) {
        // Ngủ 200ms mỗi vòng để tránh chiếm CPU không cần thiết.
        thread::sleep(Duration::from_millis(200));
    }

    // Chờ luồng `listener_handle` kết thúc (nếu thoát khỏi vòng `while` theo đường thông thường).
    let _ = listener_handle.join();
}
