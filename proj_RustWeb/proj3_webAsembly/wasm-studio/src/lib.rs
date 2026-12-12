// Sang Bước 4 (bước cuối của wasm-studio): Thanh trượt điều chỉnh ngưỡng lọc Realtime (60fps).

// Điểm hay của WebAssembly là tốc độ đủ nhanh để bạn kéo thanh trượt (input[type="range"]) tới đâu, Rust xử lý lại toàn bộ mảng pixel ảnh gốc tới đó mà không bị giật lag. Ta thêm hàm threshold (tách ảnh nhị phân trắng/đen theo ngưỡng 0..255).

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

#[wasm_bindgen]
pub fn sobel_edge(pixels: &mut [u8], width: usize, height: usize) {
    if width < 3 || height < 3 || pixels.len() < width * height * 4 {
        return;
    }

    let mut gray = vec![0_i32; width * height];
    for (i, chunk) in pixels.chunks_exact(4).take(width * height).enumerate() {
        gray[i] =
            ((299 * chunk[0] as i32 + 587 * chunk[1] as i32 + 114 * chunk[2] as i32) / 1000) as i32;
    }

    for y in 0..height {
        for x in 0..width {
            let out_idx = (y * width + x) * 4;
            if y == 0 || y == height - 1 || x == 0 || x == width - 1 {
                pixels[out_idx] = 0;
                pixels[out_idx + 1] = 0;
                pixels[out_idx + 2] = 0;
                continue;
            }

            let tl = gray[(y - 1) * width + (x - 1)];
            let t = gray[(y - 1) * width + x];
            let tr = gray[(y - 1) * width + (x + 1)];
            let l = gray[y * width + (x - 1)];
            let r = gray[y * width + (x + 1)];
            let bl = gray[(y + 1) * width + (x - 1)];
            let b = gray[(y + 1) * width + x];
            let br = gray[(y + 1) * width + (x + 1)];

            let gx = -tl + tr - 2 * l + 2 * r - bl + br;
            let gy = -tl - 2 * t - tr + bl + 2 * b + br;
            let mag = ((gx * gx + gy * gy) as f32).sqrt().min(255.0) as u8;

            pixels[out_idx] = mag;
            pixels[out_idx + 1] = mag;
            pixels[out_idx + 2] = mag;
        }
    }
}

#[wasm_bindgen] // [M] Xuất hàm lọc ngưỡng nhị phân (Threshold) cho thanh trượt realtime
pub fn threshold(pixels: &mut [u8], level: u8) {
    // [M] level là ngưỡng sáng từ 0 đến 255
    for chunk in pixels.chunks_exact_mut(4) {
        // [M] Duyệt từng pixel 4 byte RGBA
        let gray =
            ((299 * chunk[0] as u32 + 587 * chunk[1] as u32 + 114 * chunk[2] as u32) / 1000) as u8; // [M] Tính độ sáng nhanh bằng số nguyên
        let val = if gray >= level { 255 } else { 0 }; // [M] Sáng hơn ngưỡng thì thành trắng (255), ngược lại thành đen (0)
        chunk[0] = val; // [M] Gán kênh R
        chunk[1] = val; // [M] Gán kênh G
        chunk[2] = val; // [M] Gán kênh B (giữ nguyên Alpha)
    }
}
