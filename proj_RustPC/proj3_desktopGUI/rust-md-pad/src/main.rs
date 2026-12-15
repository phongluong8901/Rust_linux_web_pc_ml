// Sang Bước 3 (bước cuối của rust-md-pad): nâng cấp bộ render Markdown (hỗ trợ khối code ```, trích dẫn > , checklist - [ ] / - [x], đường kẻ ---), thêm nút chuyển Dark / Light mode và hỗ trợ kéo-thả file .md thẳng từ Windows Explorer vào cửa sổ.

use eframe::egui;
use std::fs;
use std::path::PathBuf;

struct MdPadApp {
    content: String,
    current_path: Option<PathBuf>,
    dirty: bool,
    status_msg: String,
    dark_mode: bool, // [M] Trạng thái giao diện Dark / Light
}

impl Default for MdPadApp {
    fn default() -> Self {
        Self {
            content: String::from(
                "# rust-md-pad — Buoc 3\n\n\
                 > Keo-tha bat ky file `.md` nao tu Explorer vao cua so nay de mo ngay!\n\n\
                 ## Checklist\n\
                 - [x] Cua so GUI 2 cot\n\
                 - [x] Mo/Luu file bang rfd\n\
                 - [ ] Thu bam nut Dark / Light o thanh cong cu\n\n\
                 ---\n\n\
                 ## Khoi Code\n\
                 ```rust\n\
                 fn main() {\n\
                     println!(\"Hello from rust-md-pad!\");\n\
                 }\n\
                 ```\n",
            ),
            current_path: None,
            dirty: false,
            status_msg: "San sang (ho tro keo-tha file .md)".into(),
            dark_mode: true, // [M] Mặc định bật Dark mode
        }
    }
}

impl MdPadApp {
    fn new_file(&mut self) {
        self.content.clear();
        self.current_path = None;
        self.dirty = false;
        self.status_msg = "Da tao file moi".into();
    }

    // [M] Tách hàm đọc file theo đường dẫn để dùng chung cho Open và Kéo-Thả (Drag & Drop)
    fn load_from_path(&mut self, path: PathBuf) {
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

    fn open_file(&mut self) {
        let picked = rfd::FileDialog::new()
            .add_filter("Markdown / Text", &["md", "markdown", "txt"])
            .pick_file();

        if let Some(path) = picked {
            self.load_from_path(path); // [M]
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

// [M] Nâng cấp bộ render Markdown: hỗ trợ code block (```), blockquote (>), checklist, đường kẻ (---)
fn render_markdown_preview(ui: &mut egui::Ui, markdown: &str) {
    let mut in_code_block = false;
    let mut code_buf = String::new();

    for line in markdown.lines() {
        let trimmed = line.trim_start();

        // Bắt đầu hoặc kết thúc khối code ```
        if trimmed.starts_with("```") {
            if in_code_block {
                egui::Frame::group(ui.style())
                    .fill(ui.visuals().extreme_bg_color)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new(code_buf.trim_end()).monospace());
                    });
                code_buf.clear();
                in_code_block = false;
            } else {
                in_code_block = true;
            }
            continue;
        }

        if in_code_block {
            code_buf.push_str(line);
            code_buf.push('\n');
            continue;
        }

        if trimmed == "---" || trimmed == "***" {
            ui.separator();
        } else if let Some(h1) = trimmed.strip_prefix("# ") {
            ui.label(egui::RichText::new(h1).size(24.0).strong());
            ui.separator();
        } else if let Some(h2) = trimmed.strip_prefix("## ") {
            ui.label(egui::RichText::new(h2).size(19.0).strong());
        } else if let Some(h3) = trimmed.strip_prefix("### ") {
            ui.label(egui::RichText::new(h3).size(16.0).strong());
        } else if let Some(quote) = trimmed.strip_prefix("> ") {
            egui::Frame::none()
                .inner_margin(egui::Margin {
                    left: 10.0,
                    right: 6.0,
                    top: 4.0,
                    bottom: 4.0,
                })
                .fill(ui.visuals().faint_bg_color)
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(quote).italics());
                });
        } else if let Some(done) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new("[x]")
                        .color(egui::Color32::from_rgb(80, 200, 120))
                        .strong(),
                );
                ui.label(egui::RichText::new(done).strikethrough());
            });
        } else if let Some(todo) = trimmed.strip_prefix("- [ ] ") {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("[ ]").strong());
                ui.label(todo);
            });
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

    // Nếu người dùng đang gõ dở khối code chưa đóng ``` -> vẫn hiển thị tạm
    if in_code_block && !code_buf.is_empty() {
        egui::Frame::group(ui.style())
            .fill(ui.visuals().extreme_bg_color)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new(code_buf.trim_end()).monospace());
            });
    }
}

impl eframe::App for MdPadApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // [M] Áp dụng giao diện Dark / Light
        if self.dark_mode {
            ctx.set_visuals(egui::Visuals::dark());
        } else {
            ctx.set_visuals(egui::Visuals::light());
        }

        // [M] Bắt sự kiện kéo-thả file (Drag & Drop) từ Windows Explorer vào cửa sổ
        let dropped_path = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        if let Some(path) = dropped_path {
            self.load_from_path(path);
        }

        let (want_new, want_open, want_save) = ctx.input(|i| {
            let cmd = i.modifiers.command;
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

        self.sync_window_title(ctx);

        // Thanh công cụ trên cùng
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

                // [M] Đẩy nút chuyển Dark / Light sang mép phải thanh công cụ
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let theme_label = if self.dark_mode {
                        "Light Mode"
                    } else {
                        "Dark Mode"
                    };
                    if ui.button(theme_label).clicked() {
                        self.dark_mode = !self.dark_mode;
                    }
                });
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
                ui.label(&self.status_msg);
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
                        if resp.changed() {
                            self.dirty = true;
                        }
                    });

                columns[1].heading("Live Preview");
                columns[1].separator();
                egui::ScrollArea::vertical().id_salt("preview_scroll").show(
                    &mut columns[1],
                    |ui| {
                        render_markdown_preview(ui, &self.content); // [M]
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

// 2. Chạy và kiểm tra
// PowerShell

// cargo run
// Bấm nút Light Mode / Dark Mode ở góc trên-phải để đổi giao diện tức thì.

// Thử kéo 1 file .md hoặc .txt bất kỳ từ Windows Explorer thả thẳng vào cửa sổ rust-md-pad để thấy nội dung tự nạp vào.
