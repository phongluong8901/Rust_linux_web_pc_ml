// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use eframe::egui; // Thư viện vẽ giao diện GUI
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink}; // Bộ giải mã âm thanh & kênh phát ra loa
use std::fs::File; // Mở file nhạc trên ổ đĩa
use std::io::BufReader; // Bộ đệm đọc file mượt mà cho bộ giải mã
use std::path::PathBuf; // Lưu đường dẫn file nhạc hiện tại
use std::time::Duration; // Hẹn nhịp vẽ lại GUI để cập nhật trạng thái phát

// --- 2. TRẠNG THÁI ỨNG DỤNG ---

struct MiniPlayerApp {
    // BẮT BUỘC giữ `_stream` sống suốt vòng đời app; nếu bị drop thì loa sẽ tắt ngay lập tức
    _stream: OutputStream,
    stream_handle: OutputStreamHandle, // Tay cầm để tạo Sink phát nhạc mới
    sink: Option<Sink>,                // Bộ điều khiển phát/tạm dừng/âm lượng bài hiện tại
    current_track: Option<PathBuf>,    // Đường dẫn bài nhạc đang mở
    volume: f32,                       // Mức âm lượng (0.0 = tắt tiếng, 1.0 = 100%)
    status: String,                    // Thông báo trạng thái ở dưới cùng
}

impl MiniPlayerApp {
    fn new() -> Self {
        // Kết nối tới thiết bị phát âm thanh (loa/tai nghe) mặc định của hệ điều hành
        let (_stream, stream_handle) = OutputStream::try_default()
            .expect("Khong tim thay thiet bi phat am thanh (loa/tai nghe)!");

        Self {
            _stream,
            stream_handle,
            sink: None,
            current_track: None,
            volume: 0.8, // Mặc định âm lượng 80%
            status: "San sang — Hay bam 'Mo File Nhac...' de chon MP3/WAV/FLAC/OGG".into(),
        }
    }

    // Nạp file nhạc từ ổ đĩa, giải mã bằng rodio::Decoder và phát ngay lập tức
    fn play_file(&mut self, path: PathBuf) {
        // Dừng bài cũ (nếu đang phát) trước khi mở bài mới
        if let Some(old_sink) = self.sink.take() {
            old_sink.stop();
        }

        let file = match File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                self.status = format!("Loi mo file: {e}");
                return;
            }
        };

        // Tự động nhận diện định dạng MP3 / WAV / FLAC / OGG nhờ BufReader
        let source = match Decoder::new(BufReader::new(file)) {
            Ok(s) => s,
            Err(e) => {
                self.status = format!("Khong giai ma duoc file am thanh: {e}");
                return;
            }
        };

        // Tạo Sink mới, áp dụng mức âm lượng hiện tại và đẩy luồng âm thanh vào phát
        match Sink::try_new(&self.stream_handle) {
            Ok(sink) => {
                sink.set_volume(self.volume);
                sink.append(source);
                sink.play();

                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Unknown")
                    .to_string();
                self.status = format!("Dang phat: {name}");
                self.current_track = Some(path);
                self.sink = Some(sink);
            }
            Err(e) => {
                self.status = format!("Loi tao kenh phat (Sink): {e}");
            }
        }
    }

    // Chuyển đổi giữa Tạm dừng (Pause) và Phát tiếp (Play)
    fn toggle_pause(&mut self) {
        if let Some(sink) = &self.sink {
            if sink.is_paused() {
                sink.play();
                self.status = "Dang phat tiep...".into();
            } else {
                sink.pause();
                self.status = "Da tam dung".into();
            }
        }
    }

    // Dừng hẳn bài nhạc hiện tại
    fn stop(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
            self.status = "Da dung phat".into();
        }
    }
}

// --- 3. VÒNG LẶP VẼ GIAO DIỆN GUI (EGUI) ---

impl eframe::App for MiniPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Cập nhật giao diện mỗi 200ms để nhận biết khi bài hát phát xong
        ctx.request_repaint_after(Duration::from_millis(200));

        // Kiểm tra xem bài hát đã phát hết chưa
        let is_playing = self
            .sink
            .as_ref()
            .map(|s| !s.empty() && !s.is_paused())
            .unwrap_or(false);
        let has_active_sink = self.sink.as_ref().map(|s| !s.empty()).unwrap_or(false);

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Mini Audio Player (RustPC)");
            ui.separator();

            // 1. Nút mở file nhạc
            ui.horizontal(|ui| {
                if ui.button("Mo File Nhac...").clicked() {
                    let picked = rfd::FileDialog::new()
                        .add_filter("Audio", &["mp3", "wav", "flac", "ogg"])
                        .pick_file();
                    if let Some(path) = picked {
                        self.play_file(path);
                    }
                }

                let track_name = self
                    .current_track
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("(Chua chon bai nao)");
                ui.label(egui::RichText::new(track_name).strong());
            });

            ui.add_space(12.0);

            // 2. Các nút điều khiển: Play/Pause và Stop
            ui.horizontal(|ui| {
                let play_label = if is_playing { "Pause" } else { "Play" };
                if ui.button(play_label).clicked() {
                    if has_active_sink {
                        self.toggle_pause();
                    } else if let Some(path) = self.current_track.clone() {
                        // Nếu đã bấm Stop hoặc hát xong -> bấm Play sẽ phát lại từ đầu
                        self.play_file(path);
                    }
                }

                if ui
                    .add_enabled(has_active_sink, egui::Button::new("Stop"))
                    .clicked()
                {
                    self.stop();
                }
            });

            ui.add_space(12.0);

            // 3. Thanh trượt chỉnh âm lượng (0% .. 100%)
            ui.horizontal(|ui| {
                ui.label("Am luong:");
                let slider = ui.add(
                    egui::Slider::new(&mut self.volume, 0.0..=1.0)
                        .custom_formatter(|v, _| format!("{}%", (v * 100.0).round() as u32)),
                );
                // Cập nhật âm lượng trực tiếp vào Sink ngay khi người dùng kéo thanh trượt
                if slider.changed() {
                    if let Some(sink) = &self.sink {
                        sink.set_volume(self.volume);
                    }
                }
            });

            ui.add_space(12.0);
            ui.separator();

            // 4. Dòng trạng thái
            ui.weak(&self.status);
        });
    }
}

// --- 4. HÀM MAIN KHỞI CHẠY CỬA SỔ ---

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([460.0, 210.0])
            .with_min_inner_size([380.0, 180.0]),
        ..Default::default()
    };

    eframe::run_native(
        "mini-audio-player (RustPC)",
        options,
        Box::new(|_cc| Ok(Box::new(MiniPlayerApp::new()))),
    )
}

// 4. Chạy và kiểm tra
// PowerShell

// cargo run
// Bấm Mo File Nhac... chọn 1 file .mp3 hoặc .wav (có thể dùng ngay file .wav bạn vừa ghi âm ở project mic-meter!).

// Thử bấm Pause / Play, kéo thanh trượt Am luong và bấm Stop.
