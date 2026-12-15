use macroquad::prelude::*; // Import toàn bộ hàm vẽ, xử lý chuột/phím, vector Vec2 và sinh số ngẫu nhiên

const SUB_STEPS: usize = 4; // Chia mỗi khung hình thành 4 bước vật lý nhỏ để va chạm mượt, không xuyên nhau

// Struct biểu diễn một quả bóng vật lý 2D trong không gian mô phỏng
struct Ball {
    pos: Vec2,    // Tọa độ tâm quả bóng (x, y) tính bằng pixel (gốc (0,0) ở góc trên-trái)
    vel: Vec2,    // Vector vận tốc hiện tại (vx, vy) tính bằng pixel/giây
    radius: f32,  // Bán kính quả bóng (pixel)
    mass: f32,    // Khối lượng tỉ lệ thuận với diện tích hình tròn (radius^2)
    color: Color, // Màu sắc hiển thị của quả bóng
}

impl Ball {
    // Khởi tạo quả bóng mới tại vị trí (x, y) với kích thước và vận tốc ngang ngẫu nhiên
    fn spawn(x: f32, y: f32) -> Self {
        let radius = rand::gen_range(14.0, 28.0); // Sinh ngẫu nhiên bán kính từ 14 đến 28 pixel
        let vx = rand::gen_range(-180.0, 180.0); // Sinh ngẫu nhiên vận tốc ngang ban đầu
        let palette = [
            Color::new(0.22, 0.74, 0.97, 1.0), // Xanh cyan
            Color::new(0.98, 0.45, 0.09, 1.0), // Cam
            Color::new(0.29, 0.87, 0.50, 1.0), // Xanh lá
            Color::new(0.75, 0.52, 0.99, 1.0), // Tím
            Color::new(0.98, 0.80, 0.08, 1.0), // Vàng
        ];
        let color = palette[rand::gen_range(0, palette.len())]; // Chọn ngẫu nhiên 1 màu trong bảng màu

        Self {
            pos: vec2(x, y),       // Gán vị trí tâm ban đầu
            vel: vec2(vx, 0.0),    // Gán vận tốc khởi điểm
            radius,                // Lưu bán kính
            mass: radius * radius, // Tính khối lượng theo bình phương bán kính
            color,                 // Gán màu hiển thị
        }
    }
}

// Cấu hình kích thước và tiêu đề cửa sổ OpenGL trước khi khởi chạy
fn window_conf() -> Conf {
    Conf {
        window_title: "RustPC 2D Physics Sandbox (60 FPS)".to_owned(), // Tiêu đề cửa sổ
        window_width: 1024,                                            // Chiều rộng mặc định 1024px
        window_height: 640,                                            // Chiều cao mặc định 640px
        window_resizable: true,                                        // Cho phép kéo giãn cửa sổ tự do
        ..Default::default()                                           // Giữ nguyên các thiết lập VSync/MSAA mặc định
    }
}

// Cập nhật vị trí, vận tốc và xử lý toàn bộ va chạm trong 1 khung hình
fn step_physics(balls: &mut [Ball], dt: f32, gravity: f32, restitution: f32) {
    let sub_dt = dt / SUB_STEPS as f32; // Khoảng thời gian của mỗi bước mô phỏng con
    let w = screen_width();             // Lấy chiều rộng hiện tại của vùng vẽ
    let h = screen_height();            // Lấy chiều cao hiện tại của vùng vẽ

    for _ in 0..SUB_STEPS {
        // 1. Tích phân Euler bán ẩn (Semi-implicit Euler): cập nhật vận tốc theo trọng lực rồi dịch chuyển vị trí
        for b in balls.iter_mut() {
            b.vel.y += gravity * sub_dt; // Gia tốc trọng trường kéo vận tốc trục Y hướng xuống dưới
            b.vel *= 0.9995;             // Lực cản không khí nhẹ giúp hệ thống ổn định dần theo thời gian
            b.pos += b.vel * sub_dt;     // Cập nhật tọa độ mới: s = s0 + v * dt

            // Kiểm tra va chạm với 4 biên màn hình (trái, phải, trên, dưới)
            if b.pos.x - b.radius < 0.0 { // Chạm mép trái
                b.pos.x = b.radius; // Đẩy tâm bóng ra khỏi mép tường
                b.vel.x = -b.vel.x * restitution; // Đảo chiều vận tốc X và nhân hệ số đàn hồi
            } else if b.pos.x + b.radius > w { // Chạm mép phải
                b.pos.x = w - b.radius; // Giữ bóng nằm trọn bên trong mép phải
                b.vel.x = -b.vel.x * restitution; // Nảy ngược lại sang trái
            }

            if b.pos.y - b.radius < 0.0 { // Chạm trần trên
                b.pos.y = b.radius; // Đẩy tâm bóng xuống dưới trần
                b.vel.y = -b.vel.y * restitution; // Nảy ngược xuống dưới
            } else if b.pos.y + b.radius > h { // Chạm mặt sàn dưới
                b.pos.y = h - b.radius; // Đặt bóng nằm đúng trên mặt sàn
                b.vel.y = -b.vel.y * restitution; // Nảy ngược lên trên
                b.vel.x *= 0.992; // Ma sát trượt nhẹ khi bóng lăn trên sàn
            }
        }

        // 2. Xử lý va chạm đàn hồi giữa từng cặp bóng (i, j)
        let count = balls.len();
        for i in 0..count {
            for j in (i + 1)..count {
                let delta = balls[j].pos - balls[i].pos; // Vector nối từ tâm bóng i sang tâm bóng j
                let dist = delta.length(); // Khoảng cách thực tế giữa 2 tâm bóng
                let min_dist = balls[i].radius + balls[j].radius; // Tổng bán kính (khoảng cách tối thiểu không chạm)

                if dist < min_dist { // Phát hiện 2 quả bóng đang đè lên nhau
                    let normal = if dist > 1e-5 { // Vector pháp tuyến đơn vị hướng từ i sang j
                        delta / dist
                    } else {
                        vec2(1.0, 0.0) // Tránh chia cho 0 nếu 2 tâm trùng khít nhau
                    };
                    let overlap = min_dist - dist; // Độ lún chồng chéo giữa 2 hình tròn

                    // Tách 2 quả bóng ra theo tỉ lệ nghịch với khối lượng (bóng nhẹ bị đẩy lùi nhiều hơn)
                    let total_mass = balls[i].mass + balls[j].mass;
                    balls[i].pos -= normal * (overlap * (balls[j].mass / total_mass));
                    balls[j].pos += normal * (overlap * (balls[i].mass / total_mass));

                    // Tính xung lực va chạm đàn hồi dọc theo phương pháp tuyến
                    let rel_vel = balls[j].vel - balls[i].vel; // Vận tốc tương đối của j so với i
                    let vel_along_normal = rel_vel.dot(normal); // Chiếu vận tốc tương đối lên trục va chạm

                    if vel_along_normal < 0.0 { // Chỉ phản xạ khi 2 bóng đang lao vào nhau
                        let inv_mass_sum = (1.0 / balls[i].mass) + (1.0 / balls[j].mass); // Tổng nghịch đảo khối lượng
                        let impulse = -(1.0 + restitution) * vel_along_normal / inv_mass_sum; // Độ lớn xung lực J
                        let impulse_vec = normal * impulse; // Vector xung lực J * n

                        balls[i].vel -= impulse_vec / balls[i].mass; // Cập nhật vận tốc bóng i sau va chạm
                        balls[j].vel += impulse_vec / balls[j].mass; // Cập nhật vận tốc bóng j sau va chạm
                    }
                }
            }
        }
    }
}

#[macroquad::main(window_conf)] // Macro khởi tạo cửa sổ OpenGL và vòng lặp sự kiện bất đồng bộ
async fn main() {
    let mut balls: Vec<Ball> = Vec::new(); // Danh sách chứa toàn bộ các quả bóng trên sân
    let gravity = 780.0_f32;               // Gia tốc trọng trường hướng xuống (pixel/s^2)
    let restitution = 0.85_f32;            // Hệ số nảy (0.0 = dính chặt, 1.0 = nảy hoàn hảo không mất năng lượng)
    let mut paused = false;                // Cờ tạm dừng mô phỏng vật lý

    // Thả sẵn 12 quả bóng ban đầu ở nửa trên màn hình
    for i in 0..12 {
        balls.push(Ball::spawn(160.0 + (i as f32) * 62.0, 120.0 + ((i % 3) as f32) * 45.0));
    }

    // Vòng lặp chính chạy 60 lần mỗi giây (Game Loop)
    loop {
        // Kẹp dt tối đa 0.05s để tránh bóng bay xuyên tường khi người dùng nắm kéo thanh tiêu đề cửa sổ
        let dt = get_frame_time().min(0.05);

        if is_mouse_button_pressed(MouseButton::Left) { // Click chuột trái để sinh thêm 1 quả bóng tại vị trí trỏ chuột
            let (mx, my) = mouse_position(); // Lấy tọa độ con trỏ chuột hiện tại
            balls.push(Ball::spawn(mx, my)); // Thêm bóng mới vào danh sách
        }

        if is_key_pressed(KeyCode::Space) { // Bấm phím Space để tạm dừng / tiếp tục vật lý
            paused = !paused;
        }

        if is_key_pressed(KeyCode::R) { // Bấm phím R để xóa sạch và thả lại 10 quả bóng mới
            balls.clear();
            for i in 0..10 {
                balls.push(Ball::spawn(180.0 + (i as f32) * 68.0, 110.0));
            }
        }

        if !paused { // Chỉ tính toán bước vật lý khi không ở trạng thái tạm dừng
            step_physics(&mut balls, dt, gravity, restitution);
        }

        // --- GIAI ĐOẠN RENDER KHUNG HÌNH LÊN GPU ---
        clear_background(Color::new(0.09, 0.10, 0.13, 1.0)); // Xóa khung hình cũ bằng nền xám đen dịu mắt

        for b in &balls { // Vẽ từng quả bóng kèm viền sáng tạo chiều sâu 2D
            draw_circle(b.pos.x, b.pos.y, b.radius, b.color); // Vẽ hình tròn đặc
            draw_circle_lines(b.pos.x, b.pos.y, b.radius, 2.0, Color::new(1.0, 1.0, 1.0, 0.35)); // Vẽ viền mảnh
        }

        // Vẽ thông tin HUD hướng dẫn và bộ đếm FPS ở góc trên-trái
        let status = if paused { "PAUSED" } else { "RUNNING" };
        draw_text(
            &format!("Balls: {} | FPS: {} | State: {}", balls.len(), get_fps(), status),
            16.0,
            28.0,
            22.0,
            WHITE,
        );
        draw_text(
            "Left Click: Spawn Ball | Space: Pause/Resume | R: Reset",
            16.0,
            52.0,
            18.0,
            LIGHTGRAY,
        );

        next_frame().await; // Đẩy khung hình ra màn hình và chờ nhịp VSync tiếp theo (60fps)
    }
}

// 4. Chạy và kiểm tra
// cargo run
// Click chuột trái liên tục ở nhiều độ cao khác nhau để thả thêm bóng và quan sát va chạm dây chuyền; bấm Space để tạm dừng giữa không trung và R để reset.
