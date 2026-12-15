use eframe::egui; // Import module giao diện lõi egui được đóng gói sẵn trong eframe
use egui_plot::{Line, Plot, PlotPoints}; // Import các thành phần vẽ đường đồ thị và khung biểu đồ
use std::collections::VecDeque; // Hàng đợi hai đầu để thêm điểm mới ở cuối và xóa điểm cũ ở đầu nhanh O(1)
use std::f64::consts::TAU; // Hằng số toán học 2 * PI (chu kỳ đầy đủ của hàm sin)
use std::time::{Duration, Instant}; // Đo thời gian trôi qua để sinh tín hiệu và duy trì nhịp 60fps

// Struct lưu toàn bộ trạng thái của ứng dụng vẽ biểu đồ thời gian thực
struct PlotterApp {
    samples: VecDeque<[f64; 2]>, // Bộ đệm trượt chứa các cặp tọa độ [thời_gian_giây, giá_trị]
    start_time: Instant,         // Mốc thời gian lúc khởi động app để tính trục hoành X (giây)
    last_frame: Instant, // Mốc thời gian khung hình trước đó để tính tốc độ khung hình (FPS)
    fps: f32,            // Giá trị FPS hiện tại đã làm mượt
    paused: bool,        // Cờ tạm dừng cập nhật dữ liệu mới để soi kỹ đồ thị
    auto_follow: bool,   // Tự động cuộn trục X theo dữ liệu mới nhất hay cho phép kéo tự do
    frequency_hz: f64,   // Tần số sóng mô phỏng (Hz) điều chỉnh bằng thanh trượt
    noise_amp: f64,      // Biên độ nhiễu ngẫu nhiên giả lập tín hiệu cảm biến thực tế
    max_points: usize,   // Số điểm tối đa giữ lại trên RAM (cửa sổ trượt)
}

impl Default for PlotterApp {
    fn default() -> Self {
        let now = Instant::now(); // Lấy thời điểm hiện tại làm mốc gốc
        Self {
            samples: VecDeque::with_capacity(1200), // Cấp phát sẵn bộ nhớ cho 1200 điểm mẫu
            start_time: now,                        // Gán mốc bắt đầu
            last_frame: now,                        // Gán mốc frame đầu tiên
            fps: 60.0,                              // Khởi tạo giá trị FPS hiển thị ban đầu
            paused: false,                          // Mặc định chạy ngay khi mở cửa sổ
            auto_follow: true,                      // Mặc định tự động trượt theo tín hiệu mới nhất
            frequency_hz: 1.5,                      // Tần số mặc định 1.5 chu kỳ/giây
            noise_amp: 0.15,                        // Mức nhiễu mặc định 0.15 đơn vị
            max_points: 600,                        // Giữ 600 điểm gần nhất (~10 giây ở 60fps)
        }
    }
}

impl PlotterApp {
    // Sinh 1 điểm dữ liệu mới dựa trên thời gian thực t (giây) và đẩy vào bộ đệm trượt
    fn push_simulated_sample(&mut self) {
        let t = self.start_time.elapsed().as_secs_f64(); // Tính số giây đã trôi qua từ lúc mở app
        let base_wave = (TAU * self.frequency_hz * t).sin(); // Tính giá trị sóng sin chuẩn theo tần số
        let harmonic = 0.35 * (TAU * (self.frequency_hz * 3.0) * t).cos(); // Cộng thêm sóng hài bậc 3 cho sinh động
        let pseudo_noise = ((t * 137.5).sin() * (t * 293.1).cos()) * self.noise_amp; // Tạo nhiễu giả lập không cần crate ngoài
        let value = base_wave + harmonic + pseudo_noise; // Tổng hợp tín hiệu đầu ra cuối cùng

        self.samples.push_back([t, value]); // Đẩy cặp tọa độ [X=t, Y=value] vào cuối hàng đợi
        while self.samples.len() > self.max_points {
            // Nếu vượt quá giới hạn số điểm cho phép
            self.samples.pop_front(); // Loại bỏ điểm cũ nhất ở đầu hàng đợi để tránh tràn RAM
        }
    }
}

// Triển khai trait `eframe::App` định nghĩa vòng lặp giao diện và render GPU mỗi khung hình
impl eframe::App for PlotterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now(); // Lấy thời điểm bắt đầu vẽ khung hình hiện tại
        let dt = now.duration_since(self.last_frame).as_secs_f32(); // Tính thời gian trôi qua giữa 2 frame
        self.last_frame = now; // Cập nhật lại mốc frame trước
        if dt > 0.0 {
            // Tránh phép chia cho 0 ở frame đầu tiên
            let instant_fps = 1.0 / dt; // Tính FPS tức thời của frame này
            self.fps = self.fps * 0.9 + instant_fps * 0.1; // Lọc thông thấp để số FPS hiển thị không bị nhảy loạn
        }

        if !self.paused {
            // Nếu không ở trạng thái tạm dừng
            self.push_simulated_sample(); // Lấy mẫu dữ liệu mới cho khung hình hiện tại
        }

        // Vẽ thanh điều khiển trên cùng (TopPanel) chứa các nút bấm và thanh trượt
        egui::TopBottomPanel::top("control_bar").show(ctx, |ui| {
            ui.add_space(4.0); // Tạo khoảng đệm nhỏ phía trên
            ui.horizontal_wrapped(|ui| {
                // Sắp xếp các widget theo hàng ngang, tự xuống dòng nếu hẹp
                let pause_label = if self.paused {
                    "▶ Tiep tuc"
                } else {
                    "⏸ Tam dung"
                }; // Đổi nhãn nút theo trạng thái
                if ui.button(pause_label).clicked() {
                    // Vẽ nút và kiểm tra sự kiện click chuột
                    self.paused = !self.paused; // Đảo trạng thái tạm dừng
                }

                if ui.button("🗑 Xoa du lieu").clicked() {
                    // Nút làm sạch toàn bộ điểm đang vẽ
                    self.samples.clear(); // Xóa rỗng hàng đợi mẫu
                    self.start_time = Instant::now(); // Đặt lại mốc thời gian về 0.0s
                }

                ui.checkbox(&mut self.auto_follow, "Tu dong cuon X"); // Hộp tích bật/tắt tự động bám theo tín hiệu mới

                ui.separator(); // Đường gạch dọc phân cách nhóm điều khiển
                ui.add(egui::Slider::new(&mut self.frequency_hz, 0.2..=10.0).text("Tan so (Hz)")); // Thanh trượt tần số
                ui.add(egui::Slider::new(&mut self.noise_amp, 0.0..=1.0).text("Nhieu")); // Thanh trượt biên độ nhiễu

                ui.separator(); // Đường gạch dọc phân cách phần thông số
                ui.label(format!(
                    "Diem: {} | FPS: {:.1}",
                    self.samples.len(),
                    self.fps
                )); // Hiển thị số điểm và FPS thực
            });
            ui.add_space(4.0); // Tạo khoảng đệm phía dưới thanh công cụ
        });

        // Vẽ khu vực trung tâm (CentralPanel) chiếm toàn bộ không gian còn lại cho biểu đồ
        egui::CentralPanel::default().show(ctx, |ui| {
            let points: PlotPoints = self.samples.iter().copied().collect(); // Chuyển VecDeque thành tập điểm vẽ của egui_plot
            let line = Line::new(points) // Tạo đối tượng đường gấp khúc nối các điểm mẫu
                .name("Tin hieu cam bien (CH1)") // Đặt tên hiển thị trên chú thích (Legend)
                .color(egui::Color32::from_rgb(56, 189, 248)) // Tô màu xanh cyan nổi bật trên nền tối
                .width(2.0); // Độ dày nét vẽ 2.0 pixel

            Plot::new("realtime_sensor_plot") // Khởi tạo widget biểu đồ với ID duy nhất
                .allow_zoom(true) // Cho phép lăn chuột hoặc bôi vùng để phóng to
                .allow_drag(true) // Cho phép giữ chuột trái kéo di chuyển vùng nhìn
                .allow_scroll(true) // Cho phép cuộn trục tọa độ
                .auto_bounds(egui::Vec2b::new(self.auto_follow, true)) // Tự co giãn trục X nếu bật `auto_follow`
                .x_axis_label("Thoi gian (giay)") // Nhãn trục hoành X
                .y_axis_label("Bien do") // Nhãn trục tung Y
                .show(ui, |plot_ui| {
                    // Render khung biểu đồ lên GPU
                    plot_ui.line(line); // Vẽ đường tín hiệu lên mặt phẳng tọa độ
                });
        });

        // Yêu cầu eframe vẽ lại khung hình kế tiếp sau ~16ms để duy trì vòng lặp 60fps liên tục
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default() // Cấu hình cửa sổ ứng dụng gốc của hệ điều hành
            .with_title("RustPC Realtime Plotter (60 FPS GPU)") // Tiêu đề cửa sổ
            .with_inner_size([1024.0, 600.0]), // Kích thước mặc định 1024x600 pixel
        ..Default::default() // Giữ nguyên các thiết lập đồ họa OpenGL mặc định còn lại
    };

    eframe::run_native(
        "realtime-plotter",                                  // Tên định danh ứng dụng
        options,                                             // Truyền cấu hình cửa sổ
        Box::new(|_cc| Ok(Box::new(PlotterApp::default()))), // Khởi tạo instance PlotterApp và chạy vòng lặp sự kiện
    )
}

// 4. Chạy và kiểm tra
// cargo run
// Thử kéo thanh trượt Tan so (Hz) và Nhieu để thấy sóng biến đổi ngay lập tức ở 60fps.
// Bỏ tích Tu dong cuon X, dùng chuột trái kéo khung biểu đồ và lăn con lăn chuột để zoom vào từng đỉnh sóng, sau đó bấm double-click lên vùng biểu đồ để đặt lại góc nhìn.
