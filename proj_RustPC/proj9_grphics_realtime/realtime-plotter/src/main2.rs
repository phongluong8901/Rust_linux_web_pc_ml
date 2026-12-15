// Sang Bước 2 của realtime-plotter: mở rộng thành đồ thị đa kênh (Multi-channel) kết hợp đọc trực tiếp thông số phần cứng thật của PC (CPU %, RAM % qua sysinfo) song song với tín hiệu cảm biến, có nút bật/tắt từng kênh và bảng chú thích màu (Legend).

use eframe::egui;
use egui_plot::{Legend, Line, Plot, PlotPoints}; // [M] Thêm Legend hiển thị chú thích màu từng kênh
use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::time::{Duration, Instant};
use sysinfo::System; // [M] Truy vấn tài nguyên CPU và bộ nhớ RAM thực tế của PC

struct PlotterApp {
    sensor_samples: VecDeque<[f64; 2]>, // [M] Kênh 1: Dữ liệu sóng cảm biến mô phỏng
    cpu_samples: VecDeque<[f64; 2]>,    // [M] Kênh 2: Mức sử dụng CPU toàn hệ thống (%)
    ram_samples: VecDeque<[f64; 2]>,    // [M] Kênh 3: Mức sử dụng RAM toàn hệ thống (%)
    show_sensor: bool,                  // [M] Bật/tắt hiển thị kênh Cảm biến
    show_cpu: bool,                     // [M] Bật/tắt hiển thị kênh CPU %
    show_ram: bool,                     // [M] Bật/tắt hiển thị kênh RAM %
    sys: System,            // [M] Đối tượng sysinfo giữ trạng thái đo CPU giữa các chu kỳ
    last_sys_poll: Instant, // [M] Mốc thời gian lần đọc sysinfo gần nhất (mỗi 250ms)
    latest_cpu: f64,        // [M] Giá trị CPU (%) mới nhất
    latest_ram: f64,        // [M] Giá trị RAM (%) mới nhất
    start_time: Instant,
    last_frame: Instant,
    fps: f32,
    paused: bool,
    auto_follow: bool,
    frequency_hz: f64,
    noise_amp: f64,
    max_points: usize,
}

impl Default for PlotterApp {
    fn default() -> Self {
        let now = Instant::now();
        let mut sys = System::new(); // [M] Khởi tạo bộ giám sát hệ thống
        sys.refresh_cpu_usage(); // [M] Lấy mốc CPU ban đầu
        sys.refresh_memory(); // [M] Đọc dung lượng RAM ban đầu
        let total_mem = sys.total_memory().max(1) as f64; // [M] Tránh chia cho 0
        let init_ram = (sys.used_memory() as f64 / total_mem) * 100.0; // [M] Tính % RAM hiện tại

        Self {
            sensor_samples: VecDeque::with_capacity(1200), // [M]
            cpu_samples: VecDeque::with_capacity(1200),    // [M]
            ram_samples: VecDeque::with_capacity(1200),    // [M]
            show_sensor: true,                             // [M]
            show_cpu: true,                                // [M]
            show_ram: true,                                // [M]
            sys,                                           // [M]
            last_sys_poll: now,                            // [M]
            latest_cpu: 0.0,                               // [M]
            latest_ram: init_ram,                          // [M]
            start_time: now,
            last_frame: now,
            fps: 60.0,
            paused: false,
            auto_follow: true,
            frequency_hz: 1.5,
            noise_amp: 0.15,
            max_points: 600,
        }
    }
}

impl PlotterApp {
    fn push_point(buf: &mut VecDeque<[f64; 2]>, point: [f64; 2], max_points: usize) {
        // [M] Hàm tiện ích đẩy điểm và cắt đuôi bộ đệm
        buf.push_back(point);
        while buf.len() > max_points {
            buf.pop_front();
        }
    }

    fn update_samples(&mut self) {
        // [M] Cập nhật đồng thời cả 3 kênh dữ liệu theo thời gian thực
        let t = self.start_time.elapsed().as_secs_f64();

        // [M] Chu kỳ 250ms cập nhật lại CPU% và RAM% thật từ hệ điều hành
        if self.last_sys_poll.elapsed() >= Duration::from_millis(250) {
            self.sys.refresh_cpu_usage();
            self.sys.refresh_memory();
            self.latest_cpu = self.sys.global_cpu_usage() as f64;
            let total_mem = self.sys.total_memory().max(1) as f64;
            self.latest_ram = (self.sys.used_memory() as f64 / total_mem) * 100.0;
            self.last_sys_poll = Instant::now();
        }

        let base_wave = (TAU * self.frequency_hz * t).sin();
        let harmonic = 0.35 * (TAU * (self.frequency_hz * 3.0) * t).cos();
        let pseudo_noise = ((t * 137.5).sin() * (t * 293.1).cos()) * self.noise_amp;
        let sensor_val = 50.0 + 30.0 * (base_wave + harmonic + pseudo_noise); // [M] Quy đổi về thang 0..100 cho cân đối với CPU/RAM

        Self::push_point(&mut self.sensor_samples, [t, sensor_val], self.max_points); // [M]
        Self::push_point(&mut self.cpu_samples, [t, self.latest_cpu], self.max_points); // [M]
        Self::push_point(&mut self.ram_samples, [t, self.latest_ram], self.max_points);
        // [M]
    }
}

impl eframe::App for PlotterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        if dt > 0.0 {
            let instant_fps = 1.0 / dt;
            self.fps = self.fps * 0.9 + instant_fps * 0.1;
        }

        if !self.paused {
            self.update_samples(); // [M]
        }

        egui::TopBottomPanel::top("control_bar").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let pause_label = if self.paused {
                    "▶ Tiep tuc"
                } else {
                    "⏸ Tam dung"
                };
                if ui.button(pause_label).clicked() {
                    self.paused = !self.paused;
                }

                if ui.button("🗑 Xoa du lieu").clicked() {
                    self.sensor_samples.clear(); // [M]
                    self.cpu_samples.clear(); // [M]
                    self.ram_samples.clear(); // [M]
                    self.start_time = Instant::now();
                }

                ui.checkbox(&mut self.auto_follow, "Tu dong cuon X");

                ui.separator();
                ui.checkbox(&mut self.show_sensor, "CH1: Cam bien"); // [M] Bật/tắt kênh 1
                ui.checkbox(&mut self.show_cpu, "CH2: CPU %"); // [M] Bật/tắt kênh 2
                ui.checkbox(&mut self.show_ram, "CH3: RAM %"); // [M] Bật/tắt kênh 3

                ui.separator();
                ui.add(egui::Slider::new(&mut self.frequency_hz, 0.2..=10.0).text("Tan so (Hz)"));
                ui.add(egui::Slider::new(&mut self.noise_amp, 0.0..=1.0).text("Nhieu"));

                ui.separator();
                ui.label(format!(
                    "CPU: {:.1}% | RAM: {:.1}% | FPS: {:.1}", // [M] Hiển thị thông số phần cứng & FPS trực tiếp
                    self.latest_cpu, self.latest_ram, self.fps
                ));
            });
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            Plot::new("realtime_multi_plot")
                .legend(Legend::default()) // [M] Hiển thị hộp chú thích các kênh ở góc biểu đồ
                .allow_zoom(true)
                .allow_drag(true)
                .allow_scroll(true)
                .auto_bounds(egui::Vec2b::new(self.auto_follow, true))
                .x_axis_label("Thoi gian (giay)")
                .y_axis_label("Gia tri / Phan tram (%)") // [M]
                .show(ui, |plot_ui| {
                    if self.show_sensor {
                        // [M] Vẽ kênh 1 nếu được tích chọn
                        let pts: PlotPoints = self.sensor_samples.iter().copied().collect();
                        plot_ui.line(
                            Line::new(pts)
                                .name("CH1: Cam bien")
                                .color(egui::Color32::from_rgb(56, 189, 248))
                                .width(2.0),
                        );
                    }
                    if self.show_cpu {
                        // [M] Vẽ kênh 2 (CPU %) màu cam đỏ
                        let pts: PlotPoints = self.cpu_samples.iter().copied().collect();
                        plot_ui.line(
                            Line::new(pts)
                                .name("CH2: CPU (%)")
                                .color(egui::Color32::from_rgb(249, 115, 22))
                                .width(2.0),
                        );
                    }
                    if self.show_ram {
                        // [M] Vẽ kênh 3 (RAM %) màu xanh lá
                        let pts: PlotPoints = self.ram_samples.iter().copied().collect();
                        plot_ui.line(
                            Line::new(pts)
                                .name("CH3: RAM (%)")
                                .color(egui::Color32::from_rgb(74, 222, 128))
                                .width(2.0),
                        );
                    }
                });
        });

        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustPC Realtime Multi-Channel Plotter (60 FPS)") // [M]
            .with_inner_size([1120.0, 620.0]), // [M]
        ..Default::default()
    };

    eframe::run_native(
        "realtime-plotter",
        options,
        Box::new(|_cc| Ok(Box::new(PlotterApp::default()))),
    )
}

// 3. Chạy và kiểm tra
// cargo run
// Mở thêm một ứng dụng hoặc trình duyệt để thấy đường CH2: CPU (%) (màu cam) vọt lên ngay trên đồ thị 60fps; thử tích/bỏ tích CH1 / CH2 / CH3 trên thanh công cụ để ẩn/hiện từng đường.
