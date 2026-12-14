// Sang Bước 2 của auto-macro: gắn rdev (Global Hook) để lắng nghe toàn hệ thống, ghi lại (record) thao tác chuột/bàn phím kèm khoảng trễ thời gian (delay_ms) và lưu ra file macro.json.

// Các điểm mới:

// Lắng nghe toàn cục các sự kiện: di chuyển chuột (MouseMove), nhấn/nhả chuột (MouseDown/MouseUp) và nhấn/nhả phím (KeyDown/KeyUp).

// Tự động giảm tần suất ghi MouseMove (mỗi 50ms ghi 1 điểm) để file macro.json gọn nhẹ, không bị phình to hàng nghìn dòng.

// Bấm phím Esc bất cứ lúc nào để dừng ghi và tự động lưu toàn bộ kịch bản ra macro.json.

use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use rdev::{EventType, Key as RdevKey}; // [M] Tránh trùng tên Key với enigo::Key
use serde::{Deserialize, Serialize}; // [M] Serialize/Deserialize cho kịch bản macro
use std::env;
use std::fs; // [M] Ghi file macro.json
use std::process; // [M] Thoát sạch khi bấm Esc kết thúc ghi
use std::thread;
use std::time::{Duration, Instant}; // [M] Thêm Instant để đo delay_ms giữa các thao tác

const DEFAULT_MACRO_FILE: &str = "macro.json"; // [M] File lưu kịch bản mặc định

// [M] Một bước trong kịch bản macro (khoảng trễ + hành động)
#[derive(Debug, Serialize, Deserialize)]
struct MacroStep {
    delay_ms: u64,
    action: Action,
}

// [M] Các loại hành động được ghi lại (sẽ dùng lại để phát ở Bước 3)
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
enum Action {
    MouseMove { x: i32, y: i32 },
    MouseDown { button: String },
    MouseUp { button: String },
    KeyDown { key: String },
    KeyUp { key: String },
}

fn countdown(seconds: u64) {
    for s in (1..=seconds).rev() {
        println!("Bat dau sau {s} giay... (hay click vao cua so Notepad)");
        thread::sleep(Duration::from_secs(1));
    }
}

fn demo_type(enigo: &mut Enigo) -> Result<(), Box<dyn std::error::Error>> {
    countdown(3);

    enigo.text("Xin chao! Dong nay duoc go tu dong bang Rust (enigo).")?;
    thread::sleep(Duration::from_millis(300));

    enigo.key(Key::Return, Direction::Click)?;
    thread::sleep(Duration::from_millis(300));

    let msg = "Toc do go tung ky tu mot...";
    for ch in msg.chars() {
        enigo.text(&ch.to_string())?;
        thread::sleep(Duration::from_millis(60));
    }
    enigo.key(Key::Return, Direction::Click)?;

    thread::sleep(Duration::from_millis(500));
    enigo.key(Key::Control, Direction::Press)?;
    enigo.key(Key::Unicode('a'), Direction::Click)?;
    enigo.key(Key::Control, Direction::Release)?;

    println!("Hoan tat demo_type!");
    Ok(())
}

fn demo_mouse(enigo: &mut Enigo) -> Result<(), Box<dyn std::error::Error>> {
    countdown(2);

    let (start_x, start_y) = enigo.location()?;
    println!("Vi tri chuot ban dau: ({start_x}, {start_y})");

    let steps = [(150, 0), (0, 150), (-150, 0), (0, -150)];
    for (dx, dy) in steps {
        enigo.move_mouse(dx, dy, Coordinate::Rel)?;
        thread::sleep(Duration::from_millis(350));
    }

    enigo.button(Button::Left, Direction::Click)?;

    println!("Hoan tat demo_mouse!");
    Ok(())
}

// [M] Ghi lại toàn bộ thao tác chuột/phím bằng Global Hook (rdev) và lưu ra file JSON
fn record_macro(output_file: String) -> Result<(), Box<dyn std::error::Error>> {
    println!("[RECORD] Dang ghi thao tac chuot & ban phim...");
    println!("[RECORD] Hay thu di chuyen chuot, click va go phim. Bam phim 'Esc' de DUNG va LUU.");

    let mut steps: Vec<MacroStep> = Vec::new();
    let mut last_event_time = Instant::now();
    let mut last_move_time = Instant::now();

    // rdev::listen chạy chặn (blocking) toàn hệ thống cho đến khi gọi process::exit(0)
    if let Err(err) = rdev::listen(move |event| {
        // Bấm Esc -> lưu kịch bản ra file JSON và thoát
        if let EventType::KeyPress(RdevKey::Escape) = event.event_type {
            match serde_json::to_string_pretty(&steps) {
                Ok(json) => {
                    if let Err(e) = fs::write(&output_file, json) {
                        eprintln!("[LOI] Khong ghi duoc file '{output_file}': {e}");
                    } else {
                        println!(
                            "\n[RECORD] Da dung! Luu thanh cong {} buoc vao '{output_file}'.",
                            steps.len()
                        );
                    }
                }
                Err(e) => eprintln!("[LOI] Khong chuyen duoc sang JSON: {e}"),
            }
            process::exit(0);
        }

        // Quy đổi sự kiện rdev sang enum Action
        let action = match event.event_type {
            EventType::MouseMove { x, y } => {
                // Giảm tần suất ghi MouseMove (mỗi 50ms ghi 1 lần) cho file JSON gọn
                if last_move_time.elapsed() < Duration::from_millis(50) {
                    return;
                }
                last_move_time = Instant::now();
                Action::MouseMove {
                    x: x.round() as i32,
                    y: y.round() as i32,
                }
            }
            EventType::ButtonPress(btn) => Action::MouseDown {
                button: format!("{btn:?}"),
            },
            EventType::ButtonRelease(btn) => Action::MouseUp {
                button: format!("{btn:?}"),
            },
            EventType::KeyPress(key) => Action::KeyDown {
                key: format!("{key:?}"),
            },
            EventType::KeyRelease(key) => Action::KeyUp {
                key: format!("{key:?}"),
            },
            _ => return, // Bỏ qua sự kiện cuộn chuột (Wheel) ở bước này
        };

        let delay_ms = last_event_time.elapsed().as_millis() as u64;
        last_event_time = Instant::now();

        println!("[+{delay_ms:>4}ms] {action:?}");
        steps.push(MacroStep { delay_ms, action });
    }) {
        eprintln!("[LOI] Khong khoi dong duoc Global Hook: {err:?}");
    }

    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("type") => {
            let mut enigo = Enigo::new(&Settings::default())?;
            demo_type(&mut enigo)?;
        }
        Some("mouse") => {
            let mut enigo = Enigo::new(&Settings::default())?;
            demo_mouse(&mut enigo)?;
        }
        // [M] Thêm lệnh record [ten_file.json]
        Some("record") => {
            let out_file = args
                .get(2)
                .cloned()
                .unwrap_or_else(|| DEFAULT_MACRO_FILE.to_string());
            record_macro(out_file)?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'. Ho tro: type | mouse | record [file.json]");
        }
    }

    Ok(())
}

// . Chạy và kiểm tra
// PowerShell

// cargo run -- record
// Khi terminal báo [RECORD] Dang ghi thao tac..., thử di chuột vài vòng, click vào Notepad và gõ vài chữ.

// Bấm phím Esc — chương trình sẽ tự dừng và lưu toàn bộ vào macro.json.

// Mở xem thử nội dung macro.json:

// PowerShell

// Get-Content macro.json -TotalCount 30
