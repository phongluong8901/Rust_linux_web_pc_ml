// Sang Bước 3 (bước cuối của 2d-physics-sandbox): bổ sung chế độ bắn bóng Slingshot (giữ và kéo chuột trái kèm đường chấm dự đoán quỹ đạo parabol), hiển thị vector vận tốc của từng quả bóng (phím V) và điều chỉnh trực tiếp Trọng lực / Hệ số nảy bằng các phím mũi tên ngay trong lúc mô phỏng.

use macroquad::prelude::*;

const SUB_STEPS: usize = 4;
const SLING_POWER: f32 = 4.2; // [M] Hệ số nhân biến khoảng kéo chuột (pixel) thành vận tốc bắn (pixel/s)

struct Ball {
    pos: Vec2,
    vel: Vec2,
    radius: f32,
    mass: f32,
    color: Color,
}

struct Wall {
    a: Vec2,
    b: Vec2,
    thickness: f32,
}

impl Ball {
    // [M] Khởi tạo bóng với vị trí và vector vận tốc chỉ định sẵn (dùng cho cả thả rơi lẫn bắn Slingshot)
    fn spawn_with_vel(x: f32, y: f32, vel: Vec2) -> Self {
        let radius = rand::gen_range(14.0, 26.0);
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
            vel, // [M]
            radius,
            mass: radius * radius,
            color,
        }
    }

    fn spawn(x: f32, y: f32) -> Self {
        let vx = rand::gen_range(-160.0, 160.0);
        Self::spawn_with_vel(x, y, vec2(vx, 0.0)) // [M] Tái sử dụng hàm tạo bóng tổng quát
    }
}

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

fn resolve_ball_wall(b: &mut Ball, w: &Wall, restitution: f32) {
    let ab = w.b - w.a;
    let len_sq = ab.length_squared();
    let t = if len_sq > 1e-6 {
        ((b.pos - w.a).dot(ab) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let closest = w.a + ab * t;
    let delta = b.pos - closest;
    let dist = delta.length();
    let min_dist = b.radius + w.thickness * 0.5;

    if dist < min_dist {
        let normal = if dist > 1e-5 {
            delta / dist
        } else {
            vec2(0.0, -1.0)
        };
        let overlap = min_dist - dist;
        b.pos += normal * overlap;

        let vel_along_normal = b.vel.dot(normal);
        if vel_along_normal < 0.0 {
            b.vel -= normal * ((1.0 + restitution) * vel_along_normal);
            let tangent_vel = b.vel - normal * b.vel.dot(normal);
            b.vel -= tangent_vel * 0.015;
        }
    }
}

fn step_physics(balls: &mut [Ball], walls: &[Wall], dt: f32, gravity: f32, restitution: f32) {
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

// [M] Vẽ chuỗi chấm dự đoán quỹ đạo parabol p(t) = p0 + v0*t + 0.5*g*t^2 khi đang kéo Slingshot
fn draw_trajectory_preview(origin: Vec2, launch_vel: Vec2, gravity: f32) {
    for step in 1..=22 {
        let t = (step as f32) * 0.045;
        let pred_x = origin.x + launch_vel.x * t;
        let pred_y = origin.y + launch_vel.y * t + 0.5 * gravity * t * t;
        let alpha = 1.0 - (step as f32) / 24.0;
        draw_circle(
            pred_x,
            pred_y,
            3.5,
            Color::new(0.98, 0.80, 0.08, alpha.max(0.15)),
        );
    }
}

#[macroquad::main(window_conf)]
async fn main() {
    let mut balls: Vec<Ball> = Vec::new();
    let mut walls: Vec<Wall> = default_walls();
    let mut wall_drag_start: Option<Vec2> = None;  // [M] Điểm bắt đầu khi giữ chuột phải vẽ tường
    let mut sling_drag_start: Option<Vec2> = None; // [M] Điểm neo khi giữ chuột trái kéo bắn bóng Slingshot
    let mut gravity = 780.0_f32;                   // [M] Cho phép tăng/giảm trực tiếp bằng phím Lên/Xuống
    let mut restitution = 0.85_f32;                // [M] Cho phép tăng/giảm trực tiếp bằng phím Trái/Phải
    let mut paused = false;
    let mut show_vectors = false;                  // [M] Cờ bật/tắt hiển thị vector vận tốc của từng bóng

    for i in 0..10 {
        balls.push(Ball::spawn(170.0 + (i as f32) * 65.0, 90.0 + ((i % 3) as f32) * 35.0));
    }

    loop {
        let dt = get_frame_time().min(0.05);
        let (mx, my) = mouse_position();
        let mouse_pos = vec2(mx, my);

        // [M] Nhấn chuột trái: ghi nhận điểm neo bắt đầu kéo Slingshot
        if is_mouse_button_pressed(MouseButton::Left) {
            sling_drag_start = Some(mouse_pos);
        }

        // [M] Nhả chuột trái: nếu kéo > 10px thì bắn theo lực kéo ngược chiều, ngược lại thả bóng tại chỗ
        if is_mouse_button_released(MouseButton::Left) {
            if let Some(origin) = sling_drag_start.take() {
                let pull = origin - mouse_pos;
                if pull.length() > 10.0 {
                    let launch_vel = (pull * SLING_POWER).clamp_length_max(1600.0);
                    balls.push(Ball::spawn_with_vel(origin.x, origin.y, launch_vel));
                } else {
                    balls.push(Ball::spawn(origin.x, origin.y));
                }
            }
        }

        // Giữ chuột phải vẽ thanh vật cản tĩnh
        if is_mouse_button_pressed(MouseButton::Right) {
            wall_drag_start = Some(mouse_pos);
        }

        if is_mouse_button_released(MouseButton::Right) {
            if let Some(start) = wall_drag_start.take() {
                if start.distance(mouse_pos) > 10.0 {
                    walls.push(Wall {
                        a: start,
                        b: mouse_pos,
                        thickness: 10.0,
                    });
                }
            }
        }

        // [M] Phím mũi tên Lên/Xuống: điều chỉnh gia tốc trọng trường (0 = không trọng lực)
        if is_key_pressed(KeyCode::Up) {
            gravity = (gravity + 120.0).min(2040.0);
        }
        if is_key_pressed(KeyCode::Down) {
            gravity = (gravity - 120.0).max(0.0);
        }

        // [M] Phím mũi tên Trái/Phải: điều chỉnh hệ số đàn hồi (0.10 .. 1.00)
        if is_key_pressed(KeyCode::Right) {
            restitution = (restitution + 0.05).min(1.0);
        }
        if is_key_pressed(KeyCode::Left) {
            restitution = (restitution - 0.05).max(0.10);
        }

        if is_key_pressed(KeyCode::V) { // [M] Phím V: bật/tắt tia biểu diễn vector vận tốc
            show_vectors = !show_vectors;
        }

        if is_key_pressed(KeyCode::Space) {
            paused = !paused;
        }

        if is_key_pressed(KeyCode::C) {
            walls.clear();
            wall_drag_start = None;
        }

        if is_key_pressed(KeyCode::R) {
            balls.clear();
            walls = default_walls();
            wall_drag_start = None;
            sling_drag_start = None; // [M]
            gravity = 780.0;         // [M] Khôi phục trọng lực chuẩn
            restitution = 0.85;      // [M] Khôi phục hệ số nảy chuẩn
            for i in 0..10 {
                balls.push(Ball::spawn(170.0 + (i as f32) * 65.0, 90.0));
            }
        }

        if !paused {
            step_physics(&mut balls, &walls, dt, gravity, restitution);
        }

        // --- GIAI ĐOẠN RENDER ---
        clear_background(Color::new(0.09, 0.10, 0.13, 1.0));

        let wall_color = Color::new(0.58, 0.64, 0.72, 1.0);
        for w in &walls {
            draw_line(w.a.x, w.a.y, w.b.x, w.b.y, w.thickness, wall_color);
            draw_circle(w.a.x, w.a.y, w.thickness * 0.5, wall_color);
            draw_circle(w.b.x, w.b.y, w.thickness * 0.5, wall_color);
        }

        if let Some(start) = wall_drag_start {
            let preview_color = Color::new(0.22, 0.74, 0.97, 0.65);
            draw_line(start.x, start.y, mouse_pos.x, mouse_pos.y, 10.0, preview_color);
            draw_circle(start.x, start.y, 5.0, preview_color);
            draw_circle(mouse_pos.x, mouse_pos.y, 5.0, preview_color);
        }

        // [M] Vẽ dây kéo ná Slingshot và các chấm dự đoán quỹ đạo khi đang giữ chuột trái
        if let Some(origin) = sling_drag_start {
            let pull = origin - mouse_pos;
            draw_circle_lines(origin.x, origin.y, 18.0, 2.0, YELLOW);
            draw_line(origin.x, origin.y, mouse_pos.x, mouse_pos.y, 2.5, ORANGE);
            draw_circle(mouse_pos.x, mouse_pos.y, 5.0, ORANGE);
            if pull.length() > 10.0 {
                let launch_vel = (pull * SLING_POWER).clamp_length_max(1600.0);
                draw_trajectory_preview(origin, launch_vel, gravity);
            }
        }

        for b in &balls {
            draw_circle(b.pos.x, b.pos.y, b.radius, b.color);
            draw_circle_lines(b.pos.x, b.pos.y, b.radius, 2.0, Color::new(1.0, 1.0, 1.0, 0.35));

            if show_vectors { // [M] Vẽ đoạn thẳng hướng từ tâm bóng theo vector vận tốc hiện tại
                let tip = b.pos + b.vel * 0.12;
                draw_line(b.pos.x, b.pos.y, tip.x, tip.y, 2.0, WHITE);
                draw_circle(tip.x, tip.y, 3.0, YELLOW);
            }
        }

        let status = if paused { "PAUSED" } else { "RUNNING" };
        draw_text(
            &format!(
                "Balls: {} | Walls: {} | Gravity: {:.0} | Bounce: {:.2} | FPS: {} | {}", // [M]
                balls.len(),
                walls.len(),
                gravity,
                restitution,
                get_fps(),
                status
            ),
            16.0,
            28.0,
            21.0,
            WHITE,
        );
        draw_text(
            "Left Click/Drag: Spawn or Slingshot | Right Drag: Wall | Up/Down: Gravity | Left/Right: Bounce", // [M]
            16.0,
            52.0,
            17.0,
            LIGHTGRAY,
        );
        draw_text(
            "V: Toggle Velocity Vectors | C: Clear Walls | Space: Pause | R: Reset", // [M]
            16.0,
            73.0,
            17.0,
            LIGHTGRAY,
        );

        next_frame().await;
    }
}

// 2. Chạy và kiểm tra
// cargo run
// Giữ chuột trái tại một điểm trên màn hình và kéo lùi lại để thấy chuỗi chấm vàng dự đoán đường bay parabol, sau đó nhả chuột để bắn bóng vào các máng trượt.
// Bấm phím V để bật tia vector vận tốc của toàn bộ bóng; bấm phím mũi tên Xuống (Down) nhiều lần về Gravity: 0 để quan sát môi trường không trọng lực, hoặc Phải (Right) lên Bounce: 1.00 để các quả bóng nảy vĩnh viễn không mất động năng.
