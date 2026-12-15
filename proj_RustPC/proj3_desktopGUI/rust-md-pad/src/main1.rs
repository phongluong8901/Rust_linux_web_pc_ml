// --- 1. IMPORT THƯ VIỆN ---
use eframe::egui; // egui nằm sẵn bên trong eframe, cung cấp các widget (Button, TextEdit, Panel...)

// --- 2. ĐỊNH NGHĨA TRẠNG THÁI ỨNG DỤNG (APP STATE) ---
// Trong mô hình Immediate Mode GUI của egui, toàn bộ dữ liệu giữ trong 1 struct;
// mỗi khung hình (frame), egui sẽ đọc struct này để vẽ lại giao diện.
struct MdPadApp {
    content: String, // Toàn bộ nội dung Markdown người dùng đang gõ
}

// Khởi tạo sẵn một đoạn Markdown mẫu để mở lên thấy ngay giao diện 2 cột
impl Default for MdPadApp {
    fn default() -> Self {
        Self {
            content: String::from(
                "# Chao mung den voi rust-md-pad\n\n\
                 Day la ung dung Desktop GUI thuan Rust dung **eframe/egui**.\n\n\
                 ## Tinh nang Buoc 1\n\
                 - Go ben trai, xem truoc ben phai tuc thi\n\
                 - Thanh trang thai dem so dong, so tu va so ky tu\n\n\
                 ### Thu go them ben trai nhe!\n\
                 Moi thay doi se cap nhat ngay lap tuc.",
            ),
        }
    }
}

// --- 3. HÀM RENDER MARKDOWN CƠ BẢN CHO CỘT XEM TRƯỚC ---
// Tách từng dòng văn bản và định dạng tiêu đề (#, ##, ###) hoặc gạch đầu dòng (- )
fn render_simple_preview(ui: &mut egui::Ui, markdown: &str) {
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if let Some(h1) = trimmed.strip_prefix("# ") {
            // Tiêu đề cấp 1: chữ lớn, in đậm
            ui.label(egui::RichText::new(h1).size(24.0).strong());
            ui.separator(); // Đường kẻ ngang mảnh bên dưới H1
        } else if let Some(h2) = trimmed.strip_prefix("## ") {
            // Tiêu đề cấp 2
            ui.label(egui::RichText::new(h2).size(19.0).strong());
        } else if let Some(h3) = trimmed.strip_prefix("### ") {
            // Tiêu đề cấp 3
            ui.label(egui::RichText::new(h3).size(16.0).strong());
        } else if let Some(bullet) = trimmed.strip_prefix("- ") {
            // Danh sách gạch đầu dòng
            ui.horizontal_wrapped(|ui| {
                ui.label("•");
                ui.label(bullet);
            });
        } else if trimmed.is_empty() {
            // Dòng trống -> tạo khoảng hở dọc 6px
            ui.add_space(6.0);
        } else {
            // Đoạn văn bản thường
            ui.label(line);
        }
    }
}

// --- 4. CÀI ĐẶT TRAIT `eframe::App` (VÒNG LẶP VẼ GIAO DIỆN) ---
impl eframe::App for MdPadApp {
    // Hàm `update` được gọi liên tục khi có tương tác chuột/phím
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1. Thanh trạng thái dưới cùng (Bottom Panel)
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
            });
        });

        // 2. Vùng làm việc chính (Central Panel) chia đôi thành 2 cột bằng nhau
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.columns(2, |columns| {
                // --- Cột trái: Khung soạn thảo Markdown ---
                columns[0].heading("Editor (Markdown)");
                columns[0].separator();
                egui::ScrollArea::vertical()
                    .id_salt("editor_scroll") // ID riêng để thanh cuộn trái/phải không đụng nhau
                    .show(&mut columns[0], |ui| {
                        ui.add_sized(
                            ui.available_size(), // Chiếm toàn bộ không gian còn lại của cột trái
                            egui::TextEdit::multiline(&mut self.content)
                                .font(egui::TextStyle::Monospace) // Font chữ đều dễ căn chỉnh code/markdown
                                .desired_width(f32::INFINITY),
                        );
                    });

                // --- Cột phải: Khung xem trước trực tiếp (Live Preview) ---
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

// --- 5. HÀM MAIN KHỞI CHẠY CỬA SỔ DESKTOP ---
fn main() -> eframe::Result<()> {
    // Cấu hình kích thước cửa sổ ban đầu (1000 x 650 px)
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 650.0])
            .with_min_inner_size([600.0, 400.0]),
        ..Default::default()
    };

    // Khởi chạy ứng dụng GUI native trên Windows
    eframe::run_native(
        "rust-md-pad (RustPC)",
        options,
        Box::new(|_cc| Ok(Box::new(MdPadApp::default()))),
    )
}

// 4. Chạy và kiểm tra
// PowerShell

// cargo run
// (Lần biên dịch đầu tiên của eframe sẽ tải và build đồ họa OpenGL/glow nên mất khoảng 1–2 phút; các lần sau chỉ mất vài giây).

// Khi cửa sổ bật lên, thử gõ thêm # Tieu de, ## Muc nho, - Y chinh ở cột trái để xem cột phải tự cập nhật và thanh trạng thái bên dưới nhảy số theo thời gian thực.
