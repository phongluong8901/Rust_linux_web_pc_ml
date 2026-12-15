// Sang Bước 3 (bước cuối của mini-audio-player): thêm thanh tua nhạc (Seek Bar) hiển thị thời gian mm:ss / mm:ss (get_pos + try_seek), nút tua nhanh -5s / +5s và chế độ lặp (Repeat: Off / One / All).

use eframe::egui;
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source}; // [M] Thêm Source để đọc tổng thời lượng bài hát
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Duration;

// [M] Chế độ lặp lại khi phát hết bài
#[derive(Clone, Copy, PartialEq, Eq)]
enum RepeatMode {
    Off, // Hết danh sách thì dừng
    One, // Lặp lại 1 bài hiện tại
    All, // Lặp lại toàn bộ danh sách phát
}

impl RepeatMode {
    fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Off => "Repeat: Off",
            Self::All => "Repeat: All",
            Self::One => "Repeat: One",
        }
    }
}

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

fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Unknown")
        .to_string()
}

// [M] Định dạng thời gian dạng mm:ss (vd: 03:25)
fn format_time(dur: Duration) -> String {
    let total_secs = dur.as_secs();
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins:02}:{secs:02}")
}

struct MiniPlayerApp {
    _stream: OutputStream,
    stream_handle: OutputStreamHandle,
    sink: Option<Sink>,
    playlist: Vec<PathBuf>,
    current_idx: Option<usize>,
    current_duration: Option<Duration>, // [M] Tổng thời lượng bài đang phát (nếu file có metadata)
    repeat_mode: RepeatMode,            // [M] Chế độ lặp hiện tại
    auto_next_armed: bool,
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
            current_duration: None,
            repeat_mode: RepeatMode::Off,
            auto_next_armed: false,
            volume: 0.8,
            status: "San sang — Bam 'Them Nhac...' hoac keo-tha file MP3/WAV/FLAC/OGG vao cua so"
                .into(),
        }
    }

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

        // [M] Đọc tổng thời lượng trước khi đưa source vào Sink
        let total_dur = source.total_duration();

        match Sink::try_new(&self.stream_handle) {
            Ok(sink) => {
                sink.set_volume(self.volume);
                sink.append(source);
                sink.play();

                self.status = format!("Dang phat: {}", file_label(&path));
                self.current_idx = Some(idx);
                self.current_duration = total_dur; // [M]
                self.auto_next_armed = true;
                self.sink = Some(sink);
            }
            Err(e) => {
                self.status = format!("Loi tao kenh phat (Sink): {e}");
                self.auto_next_armed = false;
            }
        }
    }

    // [M] Tua đến mốc thời gian mới bằng Sink::try_seek
    fn seek_to(&mut self, target: Duration) {
        if let Some(sink) = &self.sink {
            if let Err(e) = sink.try_seek(target) {
                self.status = format!("Khong tua duoc dinh dang nay: {e:?}");
            }
        }
    }

    // [M] Tua lùi hoặc tua tiến tương đối (vd: -5s / +5s)
    fn seek_relative(&mut self, delta_secs: f32) {
        let Some(sink) = &self.sink else {
            return;
        };
        let cur = sink.get_pos().as_secs_f32();
        let max_secs = self
            .current_duration
            .map(|d| d.as_secs_f32())
            .unwrap_or(f32::MAX);
        let next = (cur + delta_secs).clamp(0.0, max_secs);
        self.seek_to(Duration::from_secs_f32(next));
    }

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
        self.auto_next_armed = false;
        self.current_duration = None; // [M]
        if let Some(sink) = self.sink.take() {
            sink.stop();
            self.status = "Da dung phat".into();
        }
    }
}

impl eframe::App for MiniPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // [M] Cập nhật 10 lần/giây (100ms) để thanh tua & đồng hồ mm:ss chạy mượt
        ctx.request_repaint_after(Duration::from_millis(100));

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

        // [M] Xử lý tự động chuyển bài theo chế độ Repeat (Off / One / All)
        let finished = self.sink.as_ref().map(|s| s.empty()).unwrap_or(false);
        if self.auto_next_armed && finished {
            if let Some(idx) = self.current_idx {
                match self.repeat_mode {
                    RepeatMode::One => self.play_index(idx),
                    RepeatMode::All => self.play_index((idx + 1) % self.playlist.len()),
                    RepeatMode::Off => {
                        if idx + 1 < self.playlist.len() {
                            self.play_index(idx + 1);
                        } else {
                            self.auto_next_armed = false;
                            self.status = "Da phat het danh sach.".into();
                        }
                    }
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
                        .pick_files();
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

            // 2. [M] Thanh tua nhạc (Seek Bar) & Đồng hồ mm:ss
            let cur_pos = self
                .sink
                .as_ref()
                .map(|s| s.get_pos())
                .unwrap_or(Duration::ZERO);
            ui.horizontal(|ui| {
                let total_text = self
                    .current_duration
                    .map(format_time)
                    .unwrap_or_else(|| "--:--".into());
                ui.monospace(format!("{} / {}", format_time(cur_pos), total_text));

                if let Some(total) = self.current_duration {
                    let max_secs = total.as_secs_f32().max(0.1);
                    let mut pos_secs = cur_pos.as_secs_f32().min(max_secs);
                    let slider = ui.add_enabled(
                        has_active_sink,
                        egui::Slider::new(&mut pos_secs, 0.0..=max_secs).show_value(false),
                    );
                    if slider.changed() {
                        self.seek_to(Duration::from_secs_f32(pos_secs));
                    }
                } else {
                    ui.weak("(Khong doc duoc tong thoi luong de keo thanh tua)");
                }
            });

            ui.add_space(8.0);

            // 3. Hàng nút điều khiển: Prev | -5s | Play/Pause | +5s | Next | Stop | Repeat
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(has_tracks, egui::Button::new("<< Prev"))
                    .clicked()
                {
                    self.prev_track();
                }
                if ui
                    .add_enabled(has_active_sink, egui::Button::new("-5s"))
                    .clicked()
                {
                    self.seek_relative(-5.0);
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
                    .add_enabled(has_active_sink, egui::Button::new("+5s"))
                    .clicked()
                {
                    self.seek_relative(5.0);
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

                // [M] Nút chuyển chế độ lặp Off -> All -> One
                if ui.button(self.repeat_mode.label()).clicked() {
                    self.repeat_mode = self.repeat_mode.next();
                }
            });

            ui.add_space(10.0);

            // 4. Thanh trượt âm lượng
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

            // 5. Danh sách phát (Playlist)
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
            .with_inner_size([560.0, 450.0]) // [M] Mở rộng nhẹ để chứa đủ hàng nút + Seek Bar
            .with_min_inner_size([460.0, 340.0]),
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
// Mở 1–2 file .wav / .mp3 / .flac: kéo thanh tua nhạc hoặc bấm -5s / +5s để nhảy vị trí phát tức thì.

// Bấm nút Repeat: Off để chuyển lần lượt sang Repeat: All và Repeat: One.
