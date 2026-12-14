// Sang Bước 3 (bước cuối của auto-macro): phát lại (replay) kịch bản từ macro.json với tùy chọn số lần lặp (--repeat), tốc độ (--speed) và phím Esc dừng khẩn cấp.

// Các điểm mới:

// Ánh xạ chuỗi phím/nút chuột từ macro.json (rdev) sang kiểu điều khiển của enigo.

// Chạy 1 luồng phụ lắng nghe phím Esc toàn cục — bấm Esc lúc đang phát là dừng ngay lập tức (kể cả khi đang ở giữa đoạn delay_ms dài).

// Hỗ trợ --repeat <N> (số lần lặp) và --speed <X> (vd: 2.0 là nhanh gấp đôi, 0.5 là chậm một nửa).

use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use rdev::{EventType, Key as RdevKey};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::process;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
}; // [M] Cờ dừng khẩn cấp dùng chung giữa luồng phát lại và luồng nghe phím Esc
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_MACRO_FILE: &str = "macro.json";

#[derive(Debug, Serialize, Deserialize)]
struct MacroStep {
    delay_ms: u64,
    action: Action,
}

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

fn record_macro(output_file: String) -> Result<(), Box<dyn std::error::Error>> {
    println!("[RECORD] Dang ghi thao tac chuot & ban phim...");
    println!("[RECORD] Hay thu di chuyen chuot, click va go phim. Bam phim 'Esc' de DUNG va LUU.");

    let mut steps: Vec<MacroStep> = Vec::new();
    let mut last_event_time = Instant::now();
    let mut last_move_time = Instant::now();

    if let Err(err) = rdev::listen(move |event| {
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

        let action = match event.event_type {
            EventType::MouseMove { x, y } => {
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
            _ => return,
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

// [M] Đổi tên nút chuột lưu trong JSON sang enigo::Button
fn parse_button(name: &str) -> Option<Button> {
    match name {
        "Left" => Some(Button::Left),
        "Right" => Some(Button::Right),
        "Middle" => Some(Button::Middle),
        _ => None,
    }
}

// [M] Đổi tên phím rdev lưu trong JSON sang enigo::Key
fn parse_key(name: &str) -> Option<Key> {
    if let Some(rest) = name.strip_prefix("Key") {
        if rest.len() == 1 {
            let ch = rest.chars().next()?.to_ascii_lowercase();
            return Some(Key::Unicode(ch));
        }
    }
    if let Some(rest) = name.strip_prefix("Num") {
        if rest.len() == 1 {
            let ch = rest.chars().next()?;
            return Some(Key::Unicode(ch));
        }
    }

    match name {
        "Return" => Some(Key::Return),
        "Space" => Some(Key::Space),
        "Backspace" => Some(Key::Backspace),
        "Tab" => Some(Key::Tab),
        "Delete" => Some(Key::Delete),
        "CapsLock" => Some(Key::CapsLock),
        "ControlLeft" | "ControlRight" => Some(Key::Control),
        "ShiftLeft" | "ShiftRight" => Some(Key::Shift),
        "Alt" | "AltGr" => Some(Key::Alt),
        "UpArrow" => Some(Key::UpArrow),
        "DownArrow" => Some(Key::DownArrow),
        "LeftArrow" => Some(Key::LeftArrow),
        "RightArrow" => Some(Key::RightArrow),
        "Dot" => Some(Key::Unicode('.')),
        "Comma" => Some(Key::Unicode(',')),
        "Minus" => Some(Key::Unicode('-')),
        "Equal" => Some(Key::Unicode('=')),
        "Slash" => Some(Key::Unicode('/')),
        _ => None,
    }
}

// [M] Ngủ theo từng lát nhỏ 20ms để bấm Esc dừng được ngay lập tức
fn sleep_interruptible(ms: u64, stop_flag: &AtomicBool) -> bool {
    let start = Instant::now();
    let target = Duration::from_millis(ms);
    while start.elapsed() < target {
        if stop_flag.load(Ordering::Relaxed) {
            return false;
        }
        let remaining = target.saturating_sub(start.elapsed());
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
    !stop_flag.load(Ordering::Relaxed)
}

// [M] Phát lại kịch bản từ file JSON với tùy chọn số lần lặp & tốc độ
fn replay_macro(
    input_file: &str,
    repeat: usize,
    speed: f64,
) -> Result<(), Box<dyn std::error::Error>> {
    let content = fs::read_to_string(input_file)?;
    let steps: Vec<MacroStep> = serde_json::from_str(&content)?;
    if steps.is_empty() {
        println!("[REPLAY] File '{input_file}' khong co buoc nao.");
        return Ok(());
    }

    let safe_speed = speed.max(0.1);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let listener_stop = Arc::clone(&stop_flag);

    // Chạy luồng phụ lắng nghe phím Esc để dừng khẩn cấp bất cứ lúc nào
    thread::spawn(move || {
        let _ = rdev::listen(move |event| {
            if let EventType::KeyPress(RdevKey::Escape) = event.event_type {
                listener_stop.store(true, Ordering::Relaxed);
            }
        });
    });

    println!(
        "[REPLAY] Nap {} buoc tu '{input_file}' | Lap: {repeat} lan | Toc do: {safe_speed}x",
        steps.len()
    );
    println!("[REPLAY] Bam 'Esc' bat cu luc nao de DUNG KHAN CAP.");
    countdown(2);

    let mut enigo = Enigo::new(&Settings::default())?;

    'outer: for round in 1..=repeat {
        println!("[REPLAY] --- Vong {round}/{repeat} ---");
        for step in &steps {
            let scaled_delay = (step.delay_ms as f64 / safe_speed).round() as u64;
            if !sleep_interruptible(scaled_delay, &stop_flag) {
                println!("\n[REPLAY] Da nhan Esc -> DUNG KHAN CAP!");
                break 'outer;
            }

            match &step.action {
                Action::MouseMove { x, y } => {
                    let _ = enigo.move_mouse(*x, *y, Coordinate::Abs);
                }
                Action::MouseDown { button } => {
                    if let Some(btn) = parse_button(button) {
                        let _ = enigo.button(btn, Direction::Press);
                    }
                }
                Action::MouseUp { button } => {
                    if let Some(btn) = parse_button(button) {
                        let _ = enigo.button(btn, Direction::Release);
                    }
                }
                Action::KeyDown { key } => {
                    if let Some(k) = parse_key(key) {
                        let _ = enigo.key(k, Direction::Press);
                    }
                }
                Action::KeyUp { key } => {
                    if let Some(k) = parse_key(key) {
                        let _ = enigo.key(k, Direction::Release);
                    }
                }
            }
        }
    }

    println!("[REPLAY] Hoan tat!");
    // Thoát sạch vì luồng phụ rdev::listen đang chạy nền vô hạn
    process::exit(0);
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
        Some("record") => {
            let out_file = args
                .get(2)
                .cloned()
                .unwrap_or_else(|| DEFAULT_MACRO_FILE.to_string());
            record_macro(out_file)?;
        }
        // [M] Thêm lệnh replay [file.json] [--repeat N] [--speed X]
        Some("replay") => {
            let mut file = DEFAULT_MACRO_FILE.to_string();
            let mut repeat: usize = 1;
            let mut speed: f64 = 1.0;

            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--repeat" => {
                        if let Some(val) = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()) {
                            repeat = val.max(1);
                            i += 2;
                            continue;
                        }
                    }
                    "--speed" => {
                        if let Some(val) = args.get(i + 1).and_then(|s| s.parse::<f64>().ok()) {
                            speed = val;
                            i += 2;
                            continue;
                        }
                    }
                    other if !other.starts_with("--") => {
                        file = other.to_string();
                    }
                    _ => {}
                }
                i += 1;
            }

            replay_macro(&file, repeat, speed)?;
        }
        Some(other) => {
            eprintln!(
                "Lenh khong hop le: '{other}'. Ho tro: type | mouse | record [file.json] | replay [file.json] [--repeat N] [--speed X]"
            );
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// PowerShell

// # Phát lại kịch bản macro.json vừa ghi ở Bước 2 với tốc độ gấp đôi, lặp 2 lần
// cargo run -- replay macro.json --repeat 2 --speed 2.0
// Thả tay khỏi chuột và bàn phím: con trỏ chuột và chữ sẽ tự chạy lại đúng như lúc bạn ghi.

// Thử bấm Esc giữa chừng để kiểm tra cơ chế dừng khẩn cấp.
