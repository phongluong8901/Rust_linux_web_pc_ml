// Sang Bước 3 (bước cuối của realtime-plotter): mở UDP Socket (127.0.0.1:9500) trên luồng nền (std::thread + mpsc) để nhận luồng dữ liệu cảm biến/telemetry từ bên ngoài gửi tới theo thời gian thực (CH4: UDP), đồng thời bổ sung nút xuất dữ liệu ra file telemetry_export.csv.

use eframe::egui;
use egui_plot::{Legend, Line, Plot, PlotPoints};
use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::fs::File; // [M] Tạo file telemetry_export.csv khi người dùng bấm xuất dữ liệu
use std::io::Write; // [M] Ghi từng dòng dữ liệu CSV xuống ổ đĩa
use std::net::UdpSocket; // [M] Lắng nghe gói tin UDP chứa số liệu cảm biến gửi từ bên ngoài
use std::sync::mpsc::{self, Receiver}; // [M] Kênh truyền dữ liệu an toàn từ luồng nhận UDP sang luồng vẽ UI
use std::thread; // [M] Chạy vòng lặp nhận gói tin UDP ở luồng nền để không chặn 60fps
use std::time::{Duration, Instant};
use sysinfo::System;

const UDP_BIND_ADDR: &str = "127.0.0.1:9500"; // [M] Địa chỉ cổng UDP nhận dữ liệu telemetry

struct PlotterApp {
    sensor_samples: VecDeque<[f64; 2]>,
    cpu_samples: VecDeque<[f64; 2]>,
    ram_samples: VecDeque<[f64; 2]>,
    udp_samples: VecDeque<[f64; 2]>, // [M] Kênh 4: Dữ liệu thực nhận qua UDP 127.0.0.1:9500
    show_sensor: bool,
    show_cpu: bool,
    show_ram: bool,
    show_udp: bool,          // [M] Bật/tắt hiển thị kênh 4 (UDP)
    udp_rx: Receiver<f64>,   // [M] Đầu nhận giá trị số thực từ luồng UDP nền
    udp_status: String,      // [M] Trạng thái mở cổng UDP hiển thị trên thanh công cụ
    latest_udp: Option<f64>, // [M] Giá trị UDP gần nhất nhận được
    status_msg: String,      // [M] Thông báo kết quả xuất CSV hoặc trạng thái hoạt động
    sys: System,
    last_sys_poll: Instant,
    latest_cpu: f64,
    latest_ram: f64,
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
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let total_mem = sys.total_memory().max(1) as f64;
        let init_ram = (sys.used_memory() as f64 / total_mem) * 100.0;

        let (tx, rx) = mpsc::channel::<f64>(); // [M] Khởi tạo kênh truyền giữa luồng UDP và UI
        let udp_status = match UdpSocket::bind(UDP_BIND_ADDR) {
            // [M] Mở socket UDP lắng nghe gói tin
            Ok(socket) => {
                thread::spawn(move || {
                    // [M] Tách luồng nền đọc liên tục từng gói UDP
                    let mut buf = [0_u8; 512];
                    while let Ok((len, _addr)) = socket.recv_from(&mut buf) {
                        if let Ok(text) = std::str::from_utf8(&buf[..len]) {
                            for token in
                                text.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
                            {
                                if let Ok(val) = token.parse::<f64>() {
                                    if val.is_finite() && tx.send(val).is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                });
                format!("UDP: {UDP_BIND_ADDR}") // [M]
            }
            Err(e) => format!("UDP loi: {e}"), // [M]
        };

        Self {
            sensor_samples: VecDeque::with_capacity(1200),
            cpu_samples: VecDeque::with_capacity(1200),
            ram_samples: VecDeque::with_capacity(1200),
            udp_samples: VecDeque::with_capacity(1200), // [M]
            show_sensor: true,
            show_cpu: true,
            show_ram: true,
            show_udp: true,            // [M]
            udp_rx: rx,                // [M]
            udp_status,                // [M]
            latest_udp: None,          // [M]
            status_msg: String::new(), // [M]
            sys,
            last_sys_poll: now,
            latest_cpu: 0.0,
            latest_ram: init_ram,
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
        buf.push_back(point);
        while buf.len() > max_points {
            buf.pop_front();
        }
    }

    fn update_samples(&mut self) {
        let t = self.start_time.elapsed().as_secs_f64();

        // [M] Rút toàn bộ giá trị mới nhận được từ hàng đợi UDP trong frame này
        while let Ok(val) = self.udp_rx.try_recv() {
            let now_t = self.start_time.elapsed().as_secs_f64();
            self.latest_udp = Some(val);
            Self::push_point(&mut self.udp_samples, [now_t, val], self.max_points);
        }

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
        let sensor_val = 50.0 + 30.0 * (base_wave + harmonic + pseudo_noise);

        Self::push_point(&mut self.sensor_samples, [t, sensor_val], self.max_points);
        Self::push_point(&mut self.cpu_samples, [t, self.latest_cpu], self.max_points);
        Self::push_point(&mut self.ram_samples, [t, self.latest_ram], self.max_points);
    }

    // [M] Xuất toàn bộ dữ liệu các kênh đang lưu trên RAM ra file telemetry_export.csv
    fn export_csv(&mut self) {
        let out_name = "telemetry_export.csv";
        let mut file = match File::create(out_name) {
            Ok(f) => f,
            Err(e) => {
                self.status_msg = format!("Loi tao CSV: {e}");
                return;
            }
        };

        if writeln!(
            file,
            "time_s,ch1_sensor,ch2_cpu_pct,ch3_ram_pct,ch4_udp_time_s,ch4_udp_val"
        )
        .is_err()
        {
            self.status_msg = "Loi ghi header CSV".to_string();
            return;
        }

        let rows = self.sensor_samples.len().max(self.udp_samples.len());
        for i in 0..rows {
            let (t, s) = self
                .sensor_samples
                .get(i)
                .map(|p| (format!("{:.4}", p[0]), format!("{:.4}", p[1])))
                .unwrap_or_default();
            let c = self
                .cpu_samples
                .get(i)
                .map(|p| format!("{:.2}", p[1]))
                .unwrap_or_default();
            let r = self
                .ram_samples
                .get(i)
                .map(|p| format!("{:.2}", p[1]))
                .unwrap_or_default();
            let (ut, uv) = self
                .udp_samples
                .get(i)
                .map(|p| (format!("{:.4}", p[0]), format!("{:.4}", p[1])))
                .unwrap_or_default();

            if writeln!(file, "{t},{s},{c},{r},{ut},{uv}").is_err() {
                self.status_msg = "Loi ghi dong CSV".to_string();
                return;
            }
        }

        self.status_msg = format!("Da xuat {rows} dong -> {out_name}");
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
            self.update_samples();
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
                    self.sensor_samples.clear();
                    self.cpu_samples.clear();
                    self.ram_samples.clear();
                    self.udp_samples.clear(); // [M] Xóa cả bộ đệm kênh UDP
                    self.latest_udp = None; // [M]
                    self.start_time = Instant::now();
                }

                if ui.button("💾 Xuat .csv").clicked() {
                    // [M] Nút xuất dữ liệu đồ thị ra CSV
                    self.export_csv();
                }

                ui.checkbox(&mut self.auto_follow, "Tu dong cuon X");

                ui.separator();
                ui.checkbox(&mut self.show_sensor, "CH1: Cam bien");
                ui.checkbox(&mut self.show_cpu, "CH2: CPU %");
                ui.checkbox(&mut self.show_ram, "CH3: RAM %");
                ui.checkbox(&mut self.show_udp, "CH4: UDP"); // [M] Bật/tắt kênh UDP

                ui.separator();
                ui.add(egui::Slider::new(&mut self.frequency_hz, 0.2..=10.0).text("Tan so (Hz)"));
                ui.add(egui::Slider::new(&mut self.noise_amp, 0.0..=1.0).text("Nhieu"));

                ui.separator();
                let udp_val_str = self
                    .latest_udp
                    .map(|v| format!("{v:.1}"))
                    .unwrap_or_else(|| "--".to_string()); // [M]
                ui.label(format!(
                    "CPU: {:.1}% | RAM: {:.1}% | {} ({}) | FPS: {:.1}", // [M]
                    self.latest_cpu, self.latest_ram, self.udp_status, udp_val_str, self.fps
                ));
                if !self.status_msg.is_empty() {
                    // [M] Hiển thị thông báo sau khi xuất file CSV
                    ui.colored_label(egui::Color32::from_rgb(74, 222, 128), &self.status_msg);
                }
            });
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            Plot::new("realtime_multi_plot")
                .legend(Legend::default())
                .allow_zoom(true)
                .allow_drag(true)
                .allow_scroll(true)
                .auto_bounds(egui::Vec2b::new(self.auto_follow, true))
                .x_axis_label("Thoi gian (giay)")
                .y_axis_label("Gia tri / Phan tram (%)")
                .show(ui, |plot_ui| {
                    if self.show_sensor {
                        let pts: PlotPoints = self.sensor_samples.iter().copied().collect();
                        plot_ui.line(
                            Line::new(pts)
                                .name("CH1: Cam bien")
                                .color(egui::Color32::from_rgb(56, 189, 248))
                                .width(2.0),
                        );
                    }
                    if self.show_cpu {
                        let pts: PlotPoints = self.cpu_samples.iter().copied().collect();
                        plot_ui.line(
                            Line::new(pts)
                                .name("CH2: CPU (%)")
                                .color(egui::Color32::from_rgb(249, 115, 22))
                                .width(2.0),
                        );
                    }
                    if self.show_ram {
                        let pts: PlotPoints = self.ram_samples.iter().copied().collect();
                        plot_ui.line(
                            Line::new(pts)
                                .name("CH3: RAM (%)")
                                .color(egui::Color32::from_rgb(74, 222, 128))
                                .width(2.0),
                        );
                    }
                    if self.show_udp {
                        // [M] Vẽ kênh 4 (dữ liệu nhận từ UDP 127.0.0.1:9500) màu tím nổi bật
                        let pts: PlotPoints = self.udp_samples.iter().copied().collect();
                        plot_ui.line(
                            Line::new(pts)
                                .name("CH4: UDP (9500)")
                                .color(egui::Color32::from_rgb(192, 132, 252))
                                .width(2.5),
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
            .with_title("RustPC Realtime Multi-Channel Plotter (60 FPS)")
            .with_inner_size([1180.0, 620.0]), // [M] Mở rộng nhẹ chiều ngang cho đủ thanh công cụ
        ..Default::default()
    };

    eframe::run_native(
        "realtime-plotter",
        options,
        Box::new(|_cc| Ok(Box::new(PlotterApp::default()))),
    )
}

// 2. Chạy và kiểm tra
// Chạy cửa sổ realtime-plotter ở Terminal 1:
// cargo run
// Mở thêm một cửa sổ PowerShell thứ 2 và bắn thử 100 gói tin UDP sóng tam giác vào cổng 127.0.0.1:9500:
// $udp = New-Object System.Net.Sockets.UdpClient
// 1..100 | ForEach-Object {
//     $val = [Math]::Round(50 + 40 * [Math]::Sin($_ * 0.25), 2)
//     $bytes = [System.Text.Encoding]::UTF8.GetBytes("$val")
//     [void]$udp.Send($bytes, $bytes.Length, "127.0.0.1", 9500)
//     Start-Sleep -Milliseconds 50
// }
// $udp.Close()
// Đường CH4: UDP (9500) màu tím sẽ vẽ trực tiếp luồng dữ liệu gửi từ PowerShell sang; sau đó bấm 💾 Xuat .csv để xuất toàn bộ dữ liệu ra telemetry_export.csv.
