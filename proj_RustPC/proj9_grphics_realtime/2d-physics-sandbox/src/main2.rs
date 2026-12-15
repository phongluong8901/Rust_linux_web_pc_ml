// Sang Bước 2 của 2d-physics-sandbox: cho phép kéo chuột phải để vẽ các thanh vật cản tĩnh (Walls / Ramps) tùy ý trên màn hình, tính điểm gần nhất từ tâm bóng tới đoạn thẳng để bóng nảy và lăn theo đúng pháp tuyến bề mặt thanh chắn, kèm phím C xóa vật cản và R đặt lại toàn bộ.

use macroquad::prelude::*;

const SUB_STEPS: usize = 4;

struct Ball {
    pos: Vec2,
    vel: Vec2,
    radius: f32,
    mass: f32,
    color: Color,
}

// [M] Struct biểu diễn một thanh vật cản tĩnh nối từ điểm A đến điểm B
struct Wall {
    a: Vec2,         // Tọa độ đầu mút thứ nhất của thanh chắn
    b: Vec2,         // Tọa độ đầu mút thứ hai của thanh chắn
    thickness: f32,  // Độ dày nét vẽ (pixel), bán kính va chạm bằng thickness * 0.5
}

impl Ball {
    fn spawn(x: f32, y: f32) -> Self {
        let radius = rand::gen_range(14.0, 26.0); // [M] Thu gọn nhẹ bán kính tối đa để bóng lăn qua khe dốc mượt hơn
        let vx = rand::gen_range(-160.0, 160.0);
        let palette = [
            Color::new(0.22, 0.74, 0.97, 1.0),
            Color::new(0.98, 0.45, 0.09, 1.0),
            Color::new(0.29, 0.87, 0.50, 1.0),
            Color::new(0.75, 0.52, 0.99, 1.0),
            Color::new(0.98, 0.80, 0.08, 1.0),
        ];
        let color = palette[rand::gen_range(0, palette.len())];

        Self {
            pos: vec2(x, y),
            vel: vec2(vx, 0.0),
            radius,
            mass: radius * radius,
            color,
        }
    }
}

// [M] Tạo sẵn 2 máng trượt nghiêng mẫu để kiểm tra va chạm bề mặt ngay khi mở cửa sổ
fn default_walls() -> Vec<Wall> {
    vec![
        Wall {
            a: vec2(140.0, 260.0),
            b: vec2(470.0, 390.0),
            thickness: 10.0,
        },
        Wall {
            a: vec2(880.0, 320.0),
            b: vec2(530.0, 470.0),
            thickness: 10.0,
        },
    ]
}

fn window_conf() -> Conf {
    Conf {
        window_title: "RustPC 2D Physics Sandbox (60 FPS)".to_owned(),
        window_width: 1024,
        window_height: 640,
        window_resizable: true,
        ..Default::default()
    }
}

// [M] Xử lý va chạm giữa 1 quả bóng (hình tròn) và 1 thanh vật cản (đoạn thẳng có độ dày)
fn resolve_ball_wall(b: &mut Ball, w: &Wall, restitution: f32) {
    let ab = w.b - w.a; // Vector chỉ phương từ đầu A đến đầu B của thanh chắn
    let len_sq = ab.length_squared(); // Bình phương chiều dài thanh chắn
    // Chiếu tâm bóng lên đoạn thẳng AB và kẹp tham số t trong [0.0, 1.0] để tìm điểm gần nhất
    let t = if len_sq > 1e-6 {
        ((b.pos - w.a).dot(ab) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let closest = w.a + ab * t; // Điểm trên đoạn thẳng AB gần tâm quả bóng nhất
    let delta = b.pos - closest; // Vector hướng từ điểm va chạm trên tường ra tâm bóng
    let dist = delta.length(); // Khoảng cách từ tâm bóng đến trục giữa thanh chắn
    let min_dist = b.radius + w.thickness * 0.5; // Tổng bán kính bóng và nửa bề dày thanh chắn

    if dist < min_dist {
        let normal = if dist > 1e-5 {
            delta / dist // Vector pháp tuyến đơn vị vuông góc với bề mặt tiếp xúc
        } else {
            vec2(0.0, -1.0) // Hướng đẩy mặc định lên trên nếu tâm bóng trùng đúng trục thanh chắn
        };
        let overlap = min_dist - dist; // Độ lún vào thanh chắn
        b.pos += normal * overlap; // Đẩy quả bóng ra khỏi bề mặt thanh chắn

        let vel_along_normal = b.vel.dot(normal); // Thành phần vận tốc lao vào bề mặt tường
        if vel_along_normal < 0.0 {
            b.vel -= normal * ((1.0 + restitution) * vel_along_normal); // Phản xạ vận tốc theo phương pháp tuyến
            // Tạo ma sát tiếp tuyến nhẹ giúp bóng lăn thực tế trên các máng nghiêng
            let tangent_vel = b.vel - normal * b.vel.dot(normal);
            b.vel -= tangent_vel * 0.015;
        }
    }
}

fn step_physics(balls: &mut [Ball], walls: &[Wall], dt: f32, gravity: f32, restitution: f32) { // [M] Thêm tham số `walls`
    let sub_dt = dt / SUB_STEPS as f32;
    let w = screen_width();
    let h = screen_height();

    for _ in 0..SUB_STEPS {
        for b in balls.iter_mut() {
            b.vel.y += gravity * sub_dt;
            b.vel *= 0.9995;
            b.pos += b.vel * sub_dt;

            if b.pos.x - b.radius < 0.0 {
                b.pos.x = b.radius;
                b.vel.x = -b.vel.x * restitution;
            } else if b.pos.x + b.radius > w {
                b.pos.x = w - b.radius;
                b.vel.x = -b.vel.x * restitution;
            }

            if b.pos.y - b.radius < 0.0 {
                b.pos.y = b.radius;
                b.vel.y = -b.vel.y * restitution;
            } else if b.pos.y + b.radius > h {
                b.pos.y = h - b.radius;
                b.vel.y = -b.vel.y * restitution;
                b.vel.x *= 0.992;
            }

            // [M] Kiểm tra va chạm của quả bóng với toàn bộ các thanh vật cản tĩnh
            for wall in walls {
                resolve_ball_wall(b, wall, restitution);
            }
        }

        let count = balls.len();
        for i in 0..count {
            for j in (i + 1)..count {
                let delta = balls[j].pos - balls[i].pos;
                let dist = delta.length();
                let min_dist = balls[i].radius + balls[j].radius;

                if dist < min_dist {
                    let normal = if dist > 1e-5 {
                        delta / dist
                    } else {
                        vec2(1.0, 0.0)
                    };
                    let overlap = min_dist - dist;

                    let total_mass = balls[i].mass + balls[j].mass;
                    balls[i].pos -= normal * (overlap * (balls[j].mass / total_mass));
                    balls[j].pos += normal * (overlap * (balls[i].mass / total_mass));

                    let rel_vel = balls[j].vel - balls[i].vel;
                    let vel_along_normal = rel_vel.dot(normal);

                    if vel_along_normal < 0.0 {
                        let inv_mass_sum = (1.0 / balls[i].mass) + (1.0 / balls[j].mass);
                        let impulse = -(1.0 + restitution) * vel_along_normal / inv_mass_sum;
                        let impulse_vec = normal * impulse;

                        balls[i].vel -= impulse_vec / balls[i].mass;
                        balls[j].vel += impulse_vec / balls[j].mass;
                    }
                }
            }
        }
    }
}

#[macroquad::main(window_conf)]
async fn main() {
    let mut balls: Vec<Ball> = Vec::new();
    let mut walls: Vec<Wall> = default_walls(); // [M] Danh sách các thanh vật cản đang có trên sân
    let mut drag_start: Option<Vec2> = None;    // [M] Lưu điểm bắt đầu khi giữ chuột phải kéo vẽ tường
    let gravity = 780.0_f32;
    let restitution = 0.85_f32;
    let mut paused = false;

    for i in 0..10 {
        balls.push(Ball::spawn(170.0 + (i as f32) * 65.0, 90.0 + ((i % 3) as f32) * 35.0));
    }

    loop {
        let dt = get_frame_time().min(0.05);
        let (mx, my) = mouse_position(); // [M] Đọc tọa độ chuột dùng chung cho cả click và kéo thả
        let mouse_pos = vec2(mx, my);    // [M]

        if is_mouse_button_pressed(MouseButton::Left) {
            balls.push(Ball::spawn(mx, my));
        }

        // [M] Bắt đầu giữ chuột phải: ghi nhận điểm đầu tiên của thanh vật cản
        if is_mouse_button_pressed(MouseButton::Right) {
            drag_start = Some(mouse_pos);
        }

        // [M] Nhả chuột phải: chốt thanh vật cản nếu chiều dài tối thiểu > 10 pixel
        if is_mouse_button_released(MouseButton::Right) {
            if let Some(start) = drag_start.take() {
                if start.distance(mouse_pos) > 10.0 {
                    walls.push(Wall {
                        a: start,
                        b: mouse_pos,
                        thickness: 10.0,
                    });
                }
            }
        }

        if is_key_pressed(KeyCode::Space) {
            paused = !paused;
        }

        if is_key_pressed(KeyCode::C) { // [M] Phím C: xóa sạch toàn bộ các thanh vật cản hiện có
            walls.clear();
            drag_start = None;
        }

        if is_key_pressed(KeyCode::R) { // [M] Phím R: khôi phục lại bóng và 2 máng trượt mẫu ban đầu
            balls.clear();
            walls = default_walls();
            drag_start = None;
            for i in 0..10 {
                balls.push(Ball::spawn(170.0 + (i as f32) * 65.0, 90.0));
            }
        }

        if !paused {
            step_physics(&mut balls, &walls, dt, gravity, restitution); // [M]
        }

        // --- GIAI ĐOẠN RENDER ---
        clear_background(Color::new(0.09, 0.10, 0.13, 1.0));

        // [M] Vẽ toàn bộ các thanh vật cản tĩnh kèm 2 đầu bo tròn khớp bán kính va chạm
        let wall_color = Color::new(0.58, 0.64, 0.72, 1.0);
        for w in &walls {
            draw_line(w.a.x, w.a.y, w.b.x, w.b.y, w.thickness, wall_color);
            draw_circle(w.a.x, w.a.y, w.thickness * 0.5, wall_color);
            draw_circle(w.b.x, w.b.y, w.thickness * 0.5, wall_color);
        }

        // [M] Vẽ nét xem trước màu xanh dương khi đang giữ chuột phải kéo thanh vật cản
        if let Some(start) = drag_start {
            let preview_color = Color::new(0.22, 0.74, 0.97, 0.65);
            draw_line(start.x, start.y, mouse_pos.x, mouse_pos.y, 10.0, preview_color);
            draw_circle(start.x, start.y, 5.0, preview_color);
            draw_circle(mouse_pos.x, mouse_pos.y, 5.0, preview_color);
        }

        for b in &balls {
            draw_circle(b.pos.x, b.pos.y, b.radius, b.color);
            draw_circle_lines(b.pos.x, b.pos.y, b.radius, 2.0, Color::new(1.0, 1.0, 1.0, 0.35));
        }

        let status = if paused { "PAUSED" } else { "RUNNING" };
        draw_text(
            &format!(
                "Balls: {} | Walls: {} | FPS: {} | State: {}", // [M] Hiển thị thêm số lượng thanh chắn
                balls.len(),
                walls.len(),
                get_fps(),
                status
            ),
            16.0,
            28.0,
            22.0,
            WHITE,
        );
        draw_text(
            "Left Click: Spawn Ball | Right Drag: Draw Wall | C: Clear Walls | Space: Pause | R: Reset", // [M]
            16.0,
            52.0,
            18.0,
            LIGHTGRAY,
        );

        next_frame().await;
    }
}


// 2. Chạy và kiểm tra
// cargo run
// Quan sát các quả bóng rơi xuống 2 máng nghiêng mẫu và lăn dồn vào giữa; giữ chuột phải kéo vẽ thêm các phễu hoặc cầu trượt, sau đó click chuột trái thả bóng từ trên cao xuống, bấm C để xóa sạch tường chắn hoặc R để đặt lại từ đầu.
