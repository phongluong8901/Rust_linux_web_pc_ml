// Sang Bước 2 của mini-audio-player: thêm danh sách phát (Playlist) — chọn nhiều bài cùng lúc hoặc kéo-thả file nhạc từ Explorer vào cửa sổ, chuyển bài (Prev / Next), bấm chọn trực tiếp trong danh sách và tự động phát bài tiếp theo khi hết bài.

use eframe::egui;
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf}; // [M] Thêm Path để kiểm tra đuôi file nhạc khi kéo-thả
use std::time::Duration;

// [M] Kiểm tra định dạng file nhạc hợp lệ khi người dùng kéo-thả vào cửa sổ
fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp3" | "wav" | "flac" | "ogg"
            )
        })
        .unwrap_or(false)
}

// [M] Lấy tên file ngắn gọn để hiển thị trong danh sách phát
fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Unknown")
        .to_string()
}

struct MiniPlayerApp {
    _stream: OutputStream,
    stream_handle: OutputStreamHandle,
    sink: Option<Sink>,
    playlist: Vec<PathBuf>,     // [M] Danh sách các bài nhạc đã nạp
    current_idx: Option<usize>, // [M] Vị trí bài đang phát trong playlist
    auto_next_armed: bool,      // [M] Bật cờ tự chuyển bài khi phát xong (tắt khi bấm Stop)
    volume: f32,
    status: String,
}

impl MiniPlayerApp {
    fn new() -> Self {
        let (_stream, stream_handle) = OutputStream::try_default()
            .expect("Khong tim thay thiet bi phat am thanh (loa/tai nghe)!");

        Self {
            _stream,
            stream_handle,
            sink: None,
            playlist: Vec::new(),
            current_idx: None,
            auto_next_armed: false,
            volume: 0.8,
            status: "San sang — Bam 'Them Nhac...' hoac keo-tha file MP3/WAV/FLAC/OGG vao cua so"
                .into(),
        }
    }

    // [M] Thêm nhiều file vào playlist; nếu chưa phát bài nào thì tự phát bài đầu tiên vừa thêm
    fn add_tracks(&mut self, paths: Vec<PathBuf>) {
        let first_new_idx = self.playlist.len();
        let mut added = 0_usize;

        for p in paths {
            if p.is_file() && is_audio_file(&p) {
                self.playlist.push(p);
                added += 1;
            }
        }

        if added == 0 {
            return;
        }

        self.status = format!("Da them {added} bai vao danh sach phat.");
        if self.current_idx.is_none() {
            self.play_index(first_new_idx);
        }
    }

    // [M] Phát bài hát tại vị trí `idx` trong playlist
    fn play_index(&mut self, idx: usize) {
        let Some(path) = self.playlist.get(idx).cloned() else {
            return;
        };

        if let Some(old_sink) = self.sink.take() {
            old_sink.stop();
        }

        let file = match File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                self.status = format!("Loi mo file: {e}");
                self.auto_next_armed = false;
                return;
            }
        };

        let source = match Decoder::new(BufReader::new(file)) {
            Ok(s) => s,
            Err(e) => {
                self.status = format!("Khong giai ma duoc file: {e}");
                self.auto_next_armed = false;
                return;
            }
        };

        match Sink::try_new(&self.stream_handle) {
            Ok(sink) => {
                sink.set_volume(self.volume);
                sink.append(source);
                sink.play();

                self.status = format!("Dang phat: {}", file_label(&path));
                self.current_idx = Some(idx);
                self.auto_next_armed = true;
                self.sink = Some(sink);
            }
            Err(e) => {
                self.status = format!("Loi tao kenh phat (Sink): {e}");
                self.auto_next_armed = false;
            }
        }
    }

    // [M] Chuyển sang bài kế tiếp (quay vòng về đầu nếu đang ở cuối danh sách)
    fn next_track(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        let next = match self.current_idx {
            Some(i) => (i + 1) % self.playlist.len(),
            None => 0,
        };
        self.play_index(next);
    }

    // [M] Quay lại bài trước đó
    fn prev_track(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        let prev = match self.current_idx {
            Some(0) | None => self.playlist.len() - 1,
            Some(i) => i - 1,
        };
        self.play_index(prev);
    }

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

    fn stop(&mut self) {
        self.auto_next_armed = false; // [M] Tắt tự chuyển bài khi người dùng chủ động Stop
        if let Some(sink) = self.sink.take() {
            sink.stop();
            self.status = "Da dung phat".into();
        }
    }
}

impl eframe::App for MiniPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(200));

        // [M] Bắt sự kiện kéo-thả nhiều file nhạc từ Explorer vào cửa sổ
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            self.add_tracks(dropped);
        }

        // [M] Tự động chuyển bài tiếp theo khi bài hiện tại phát hết
        let finished = self.sink.as_ref().map(|s| s.empty()).unwrap_or(false);
        if self.auto_next_armed && finished {
            if let Some(idx) = self.current_idx {
                if idx + 1 < self.playlist.len() {
                    self.play_index(idx + 1);
                } else {
                    self.auto_next_armed = false;
                    self.status = "Da phat het danh sach.".into();
                }
            }
        }

        let is_playing = self
            .sink
            .as_ref()
            .map(|s| !s.empty() && !s.is_paused())
            .unwrap_or(false);
        let has_active_sink = self.sink.as_ref().map(|s| !s.empty()).unwrap_or(false);
        let has_tracks = !self.playlist.is_empty();

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Mini Audio Player (RustPC)");
            ui.separator();

            // 1. Thanh thêm nhạc & xóa danh sách
            ui.horizontal(|ui| {
                if ui.button("Them Nhac...").clicked() {
                    let picked = rfd::FileDialog::new()
                        .add_filter("Audio", &["mp3", "wav", "flac", "ogg"])
                        .pick_files(); // [M] Chọn nhiều file cùng lúc
                    if let Some(paths) = picked {
                        self.add_tracks(paths);
                    }
                }

                if ui
                    .add_enabled(has_tracks, egui::Button::new("Xoa Playlist"))
                    .clicked()
                {
                    self.stop();
                    self.playlist.clear();
                    self.current_idx = None;
                    self.status = "Da xoa danh sach phat.".into();
                }

                let now_playing = self
                    .current_idx
                    .and_then(|i| self.playlist.get(i))
                    .map(|p| file_label(p))
                    .unwrap_or_else(|| "(Chua chon bai nao)".into());
                ui.label(egui::RichText::new(now_playing).strong());
            });

            ui.add_space(10.0);

            // 2. [M] Hàng nút điều khiển đầy đủ: Prev | Play/Pause | Next | Stop
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(has_tracks, egui::Button::new("<< Prev"))
                    .clicked()
                {
                    self.prev_track();
                }

                let play_label = if is_playing { "Pause" } else { "Play" };
                if ui
                    .add_enabled(has_tracks, egui::Button::new(play_label))
                    .clicked()
                {
                    if has_active_sink {
                        self.toggle_pause();
                    } else {
                        let idx = self.current_idx.unwrap_or(0);
                        self.play_index(idx);
                    }
                }

                if ui
                    .add_enabled(has_tracks, egui::Button::new("Next >>"))
                    .clicked()
                {
                    self.next_track();
                }

                if ui
                    .add_enabled(has_active_sink, egui::Button::new("Stop"))
                    .clicked()
                {
                    self.stop();
                }
            });

            ui.add_space(10.0);

            // 3. Thanh trượt âm lượng
            ui.horizontal(|ui| {
                ui.label("Am luong:");
                let slider = ui.add(
                    egui::Slider::new(&mut self.volume, 0.0..=1.0)
                        .custom_formatter(|v, _| format!("{}%", (v * 100.0).round() as u32)),
                );
                if slider.changed() {
                    if let Some(sink) = &self.sink {
                        sink.set_volume(self.volume);
                    }
                }
            });

            ui.add_space(10.0);
            ui.separator();

            // 4. [M] Danh sách phát (Playlist) — bấm vào bất kỳ bài nào để phát ngay
            ui.label(
                egui::RichText::new(format!("Danh sach phat ({} bai):", self.playlist.len()))
                    .strong(),
            );
            let mut clicked_idx: Option<usize> = None;
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .show(ui, |ui| {
                    if self.playlist.is_empty() {
                        ui.weak("  (Trong — bam 'Them Nhac...' hoac keo-tha file vao day)");
                    } else {
                        for (idx, path) in self.playlist.iter().enumerate() {
                            let is_selected = self.current_idx == Some(idx);
                            let prefix = if is_selected { "> " } else { "  " };
                            let text = format!("{prefix}{}. {}", idx + 1, file_label(path));
                            if ui.selectable_label(is_selected, text).clicked() {
                                clicked_idx = Some(idx);
                            }
                        }
                    }
                });
            if let Some(idx) = clicked_idx {
                self.play_index(idx);
            }

            ui.separator();
            ui.weak(&self.status);
        });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([520.0, 420.0]) // [M] Tăng chiều cao chứa Playlist
            .with_min_inner_size([400.0, 320.0]),
        ..Default::default()
    };

    eframe::run_native(
        "mini-audio-player (RustPC)",
        options,
        Box::new(|_cc| Ok(Box::new(MiniPlayerApp::new()))),
    )
}

// 2. Chạy và kiểm tra
// PowerShell

// cargo run
// Bấm Them Nhac... chọn 2–3 file .mp3 / .wav cùng lúc (hoặc kéo-thả thẳng từ Explorer vào cửa sổ).

// Bấm trực tiếp vào tên bài trong danh sách phát hoặc dùng nút << Prev / Next >> để chuyển bài.

// Để bài hát chạy hết: trình phát sẽ tự động nhảy sang bài kế tiếp.
