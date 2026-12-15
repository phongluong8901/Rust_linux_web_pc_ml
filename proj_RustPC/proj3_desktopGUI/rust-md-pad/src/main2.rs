// Sang Bước 2 của rust-md-pad: tích hợp hộp thoại chọn file chuẩn Windows bằng rfd, thêm thanh công cụ (New / Open / Save / Save As), phím tắt Ctrl+N / Ctrl+O / Ctrl+S, và hiển thị dấu * trên tiêu đề cửa sổ khi có thay đổi chưa lưu.

use eframe::egui;
use std::fs; // [M] Đọc/ghi file .md xuống ổ đĩa
use std::path::PathBuf; // [M] Lưu đường dẫn file đang mở

struct MdPadApp {
    content: String,
    current_path: Option<PathBuf>, // [M] Đường dẫn file hiện tại (None = file mới chưa lưu)
    dirty: bool,                   // [M] Đánh dấu có thay đổi chưa lưu (*)
    status_msg: String,            // [M] Thông báo ngắn ở thanh trạng thái (vd: "Da luu!")
}

impl Default for MdPadApp {
    fn default() -> Self {
        Self {
            content: String::from(
                "# Chao mung den voi rust-md-pad\n\n\
                 Day la ung dung Desktop GUI thuan Rust dung **eframe/egui**.\n\n\
                 ## Tinh nang Buoc 2\n\
                 - Bam Ctrl+O de mo file .md\n\
                 - Bam Ctrl+S de luu file\n\
                 - Bam Ctrl+N de tao file moi",
            ),
            current_path: None,
            dirty: false,
            status_msg: "San sang".into(),
        }
    }
}

// [M] Các thao tác file: Tạo mới, Mở, Lưu và Lưu thành file mới
impl MdPadApp {
    fn new_file(&mut self) {
        self.content.clear();
        self.current_path = None;
        self.dirty = false;
        self.status_msg = "Da tao file moi".into();
    }

    fn open_file(&mut self) {
        let picked = rfd::FileDialog::new()
            .add_filter("Markdown / Text", &["md", "markdown", "txt"])
            .pick_file();

        if let Some(path) = picked {
            match fs::read_to_string(&path) {
                Ok(text) => {
                    self.content = text;
                    self.status_msg = format!("Da mo: {}", path.display());
                    self.current_path = Some(path);
                    self.dirty = false;
                }
                Err(e) => {
                    self.status_msg = format!("Loi mo file: {e}");
                }
            }
        }
    }

    fn save_file(&mut self) {
        if let Some(path) = &self.current_path {
            match fs::write(path, &self.content) {
                Ok(()) => {
                    self.dirty = false;
                    self.status_msg = format!("Da luu: {}", path.display());
                }
                Err(e) => {
                    self.status_msg = format!("Loi luu file: {e}");
                }
            }
        } else {
            self.save_file_as();
        }
    }

    fn save_file_as(&mut self) {
        let picked = rfd::FileDialog::new()
            .add_filter("Markdown", &["md"])
            .set_file_name("untitled.md")
            .save_file();

        if let Some(path) = picked {
            match fs::write(&path, &self.content) {
                Ok(()) => {
                    self.dirty = false;
                    self.status_msg = format!("Da luu: {}", path.display());
                    self.current_path = Some(path);
                }
                Err(e) => {
                    self.status_msg = format!("Loi luu file: {e}");
                }
            }
        }
    }

    // [M] Cập nhật tiêu đề cửa sổ kèm tên file và dấu '*' nếu chưa lưu
    fn sync_window_title(&self, ctx: &egui::Context) {
        let name = self
            .current_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("Untitled");
        let star = if self.dirty { "*" } else { "" };
        let title = format!("{name}{star} — rust-md-pad");
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }
}

fn render_simple_preview(ui: &mut egui::Ui, markdown: &str) {
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if let Some(h1) = trimmed.strip_prefix("# ") {
            ui.label(egui::RichText::new(h1).size(24.0).strong());
            ui.separator();
        } else if let Some(h2) = trimmed.strip_prefix("## ") {
            ui.label(egui::RichText::new(h2).size(19.0).strong());
        } else if let Some(h3) = trimmed.strip_prefix("### ") {
            ui.label(egui::RichText::new(h3).size(16.0).strong());
        } else if let Some(bullet) = trimmed.strip_prefix("- ") {
            ui.horizontal_wrapped(|ui| {
                ui.label("•");
                ui.label(bullet);
            });
        } else if trimmed.is_empty() {
            ui.add_space(6.0);
        } else {
            ui.label(line);
        }
    }
}

impl eframe::App for MdPadApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // [M] Bắt phím tắt Ctrl+N, Ctrl+O, Ctrl+S toàn cửa sổ
        let (want_new, want_open, want_save) = ctx.input(|i| {
            let cmd = i.modifiers.command; // Ctrl trên Windows/Linux, Cmd trên macOS
            (
                cmd && i.key_pressed(egui::Key::N),
                cmd && i.key_pressed(egui::Key::O),
                cmd && i.key_pressed(egui::Key::S),
            )
        });
        if want_new {
            self.new_file();
        }
        if want_open {
            self.open_file();
        }
        if want_save {
            self.save_file();
        }

        self.sync_window_title(ctx); // [M]

        // [M] Thanh công cụ trên cùng (Top Panel)
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("New (Ctrl+N)").clicked() {
                    self.new_file();
                }
                if ui.button("Open (Ctrl+O)").clicked() {
                    self.open_file();
                }
                if ui.button("Save (Ctrl+S)").clicked() {
                    self.save_file();
                }
                if ui.button("Save As...").clicked() {
                    self.save_file_as();
                }
            });
        });

        // Thanh trạng thái dưới cùng
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            let lines = self.content.lines().count();
            let words = self.content.split_whitespace().count();
            let chars = self.content.chars().count();

            ui.horizontal(|ui| {
                ui.label(format!("Dong: {lines}"));
                ui.separator();
                ui.label(format!("Tu: {words}"));
                ui.separator();
                ui.label(format!("Ky tu: {chars}"));
                ui.separator();
                ui.label(&self.status_msg); // [M] Hiện trạng thái Mở/Lưu file
            });
        });

        // Vùng làm việc chính chia 2 cột
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.columns(2, |columns| {
                columns[0].heading("Editor (Markdown)");
                columns[0].separator();
                egui::ScrollArea::vertical()
                    .id_salt("editor_scroll")
                    .show(&mut columns[0], |ui| {
                        let resp = ui.add_sized(
                            ui.available_size(),
                            egui::TextEdit::multiline(&mut self.content)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY),
                        );
                        // [M] Đánh dấu dirty = true ngay khi người dùng sửa nội dung
                        if resp.changed() {
                            self.dirty = true;
                        }
                    });

                columns[1].heading("Live Preview");
                columns[1].separator();
                egui::ScrollArea::vertical().id_salt("preview_scroll").show(
                    &mut columns[1],
                    |ui| {
                        render_simple_preview(ui, &self.content);
                    },
                );
            });
        });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 650.0])
            .with_min_inner_size([600.0, 400.0]),
        ..Default::default()
    };

    eframe::run_native(
        "rust-md-pad (RustPC)",
        options,
        Box::new(|_cc| Ok(Box::new(MdPadApp::default()))),
    )
}

// . Chạy và kiểm tra
// PowerShell

// cargo run
// Gõ thêm vài ký tự ở cột trái → thanh tiêu đề cửa sổ sẽ đổi thành Untitled* — rust-md-pad.

// Bấm Ctrl+S → hộp thoại Windows bật lên để lưu ra file .md, dấu * biến mất và thanh trạng thái báo Da luu: ....

// Bấm Ctrl+N tạo trang trắng rồi Ctrl+O mở lại file vừa lưu.
