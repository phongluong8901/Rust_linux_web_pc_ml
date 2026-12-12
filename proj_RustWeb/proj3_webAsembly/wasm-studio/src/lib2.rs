// Sang Bước 2: Lọc ảnh trực tiếp trên <canvas> bằng Rust WASM (Grayscale & Invert) + đo tốc độ (ms).

// Không cần sửa Cargo.toml. Trong <canvas>, ảnh được lưu thành mảng byte phẳng [R, G, B, A, R, G, B, A, ...]. Khi truyền &mut [u8] vào Rust, wasm-bindgen tự copy mảng pixel sang bộ nhớ WASM, Rust xử lý hàng triệu byte bằng vòng lặp native rồi trả lại cho <canvas>.

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn greet(name: &str) -> String {
    format!("Xin chao {}, day la Rust chay bang WebAssembly!", name)
}

#[wasm_bindgen]
pub fn heavy_sum(n: u64) -> u64 {
    let mut total: u64 = 0;
    for i in 1..=n {
        total = total.wrapping_add(i);
    }
    total
}

#[wasm_bindgen]
pub fn grayscale(pixels: &mut [u8]) {
    for chunk in pixels.chunks_exact_mut(4) {
        let r = chunk[0] as f32;
        let g = chunk[1] as f32;
        let b = chunk[2] as f32;
        let gray = (0.299 * r + 0.587 * g + 0.114 * b) as u8;
        chunk[0] = gray;
        chunk[1] = gray;
        chunk[2] = gray;
    }
}

#[wasm_bindgen]
pub fn invert(pixels: &mut [u8]) {
    for chunk in pixels.chunks_exact_mut(4) {
        chunk[0] = 255 - chunk[0];
        chunk[1] = 255 - chunk[1];
        chunk[2] = 255 - chunk[2];
    }
}

#[wasm_bindgen] // [M] Xuất hàm phát hiện viền ảnh (Sobel) cho JS gọi
pub fn sobel_edge(pixels: &mut [u8], width: usize, height: usize) {
    // [M] Cần thêm width, height để tính tọa độ 2D
    if width < 3 || height < 3 || pixels.len() < width * height * 4 {
        // [M] Tránh lỗi out-of-bounds nếu ảnh quá nhỏ
        return; // [M] Thoát sớm nếu dữ liệu không hợp lệ
    }

    let mut gray = vec![0_i32; width * height]; // [M] Tạo mảng độ xám tạm để đọc 8 pixel lân cận không bị ghi đè
    for (i, chunk) in pixels.chunks_exact(4).take(width * height).enumerate() {
        // [M] Chuyển toàn bộ ảnh sang mức xám 1 kênh
        gray[i] =
            ((299 * chunk[0] as i32 + 587 * chunk[1] as i32 + 114 * chunk[2] as i32) / 1000) as i32;
        // [M] Tính nhanh bằng số nguyên
    }

    for y in 0..height {
        // [M] Duyệt từng hàng pixel
        for x in 0..width {
            // [M] Duyệt từng cột pixel
            let out_idx = (y * width + x) * 4; // [M] Vị trí byte R của pixel (x, y) trong mảng RGBA gốc
            if y == 0 || y == height - 1 || x == 0 || x == width - 1 {
                // [M] Bỏ qua viền ngoài cùng (không đủ 8 lân cận)
                pixels[out_idx] = 0; // [M] Tô đen viền ảnh (R)
                pixels[out_idx + 1] = 0; // [M] Tô đen viền ảnh (G)
                pixels[out_idx + 2] = 0; // [M] Tô đen viền ảnh (B)
                continue; // [M] Chuyển sang pixel tiếp theo
            }

            let tl = gray[(y - 1) * width + (x - 1)]; // [M] Top-Left
            let t = gray[(y - 1) * width + x]; // [M] Top
            let tr = gray[(y - 1) * width + (x + 1)]; // [M] Top-Right
            let l = gray[y * width + (x - 1)]; // [M] Left
            let r = gray[y * width + (x + 1)]; // [M] Right
            let bl = gray[(y + 1) * width + (x - 1)]; // [M] Bottom-Left
            let b = gray[(y + 1) * width + x]; // [M] Bottom
            let br = gray[(y + 1) * width + (x + 1)]; // [M] Bottom-Right

            let gx = -tl + tr - 2 * l + 2 * r - bl + br; // [M] Đạo hàm độ sáng theo trục ngang (viền đứng)
            let gy = -tl - 2 * t - tr + bl + 2 * b + br; // [M] Đạo hàm độ sáng theo trục dọc (viền ngang)
            let mag = ((gx * gx + gy * gy) as f32).sqrt().min(255.0) as u8; // [M] Độ lớn vector viền, kẹp tối đa 255

            pixels[out_idx] = mag; // [M] Gán độ sáng viền vào kênh R
            pixels[out_idx + 1] = mag; // [M] Gán độ sáng viền vào kênh G
            pixels[out_idx + 2] = mag; // [M] Gán độ sáng viền vào kênh B (giữ nguyên Alpha)
        }
    }
}

// 3. Build lại và kiểm tra
// Mở một terminal khác (giữ nguyên terminal đang chạy python -m http.server 8080) rồi build lại .wasm:
// python -m http.server 8088 --bind 127.0.0.1

// PowerShell

// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj3_webAsembly\wasm-studio
// $env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
// wasm-pack build --target web
