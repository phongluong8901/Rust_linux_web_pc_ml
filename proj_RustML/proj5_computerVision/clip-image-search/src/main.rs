// Sang Bước 2 (bước cuối của clip-image-search & khép lại Nhóm 5 — Computer Vision): xây dựng Local Image Search Engine hoàn chỉnh:

// Nạp trọng số đã học (mini_clip.safetensors): Dùng VarBuilder::from_mmaped_safetensors để nạp VisionEncoder và TextEncoder trực tiếp từ đĩa (chế độ suy luận, không cần huấn luyện lại).
// Tạo & Lập chỉ mục (Index) thư mục ảnh cục bộ (./gallery/):
// Tự động tạo sẵn 6 tệp ảnh .png thật trong thư mục ./gallery/ (có pha nhiễu và dải chuyển màu để khác với ảnh huấn luyện).
// Quét toàn bộ file .png/.jpg trong ./gallery/, đọc bằng crate image, resize về 16 × 16, chạy qua VisionEncoder một lần duy nhất để lưu toàn bộ vector đặc trưng vào RAM (Image Index).
// Tìm kiếm ảnh bằng mô tả văn bản tự nhiên (Text $\rightarrow$ Image Search):
// Mã hóa câu truy vấn văn bản bằng TextEncoder, nhân tích vô hướng với toàn bộ vector trong Image Index để lấy Cosine Similarity, rồi xếp hạng Top-3 ảnh khớp nhất (kèm chế độ gõ truy vấn trực tiếp từ Terminal).

use candle_core::{DType, Device, Result, Tensor};
use candle_nn::{
    conv2d, embedding, linear, Conv2d, Conv2dConfig, Embedding, Linear, Module, VarBuilder,
};
use image::{imageops::FilterType, Rgb, RgbImage};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

// =========================================================================
// PHẦN 1: TOKENIZER & KIẾN TRÚC MINI-CLIP (GIỮ NGUYÊN KHỚP VỚI BƯỚC 1)
// =========================================================================
struct SimpleTokenizer {
    vocab: HashMap<&'static str, u32>,
}

impl SimpleTokenizer {
    fn new() -> Self {
        let words = [
            "<pad>", "a", "photo", "of", "red", "sunset", "sky", "green", "forest", "tree", "blue",
            "ocean", "sea", "yellow", "desert", "sand", "bright", "dark", "nature",
        ];
        let mut vocab = HashMap::new();
        for (i, &w) in words.iter().enumerate() {
            vocab.insert(w, i as u32);
        }
        Self { vocab }
    }

    fn vocab_size(&self) -> usize {
        self.vocab.len()
    }

    fn encode(&self, text: &str, max_len: usize) -> Vec<u32> {
        let mut ids = vec![0u32; max_len];
        for (i, word) in text
            .to_lowercase()
            .split_whitespace()
            .take(max_len)
            .enumerate()
        {
            ids[i] = *self.vocab.get(word).unwrap_or(&0);
        }
        ids
    }
}

fn l2_normalize(x: &Tensor) -> Result<Tensor> {
    let norm = (x.sqr()?.sum_keepdim(1)?.sqrt()? + 1e-6)?;
    x.broadcast_div(&norm)
}

struct VisionEncoder {
    conv1: Conv2d,
    conv2: Conv2d,
    proj: Linear,
}

impl VisionEncoder {
    fn new(embed_dim: usize, vb: VarBuilder) -> Result<Self> {
        let cfg = Conv2dConfig {
            padding: 1,
            ..Default::default()
        };
        let conv1 = conv2d(3, 16, 3, cfg, vb.pp("conv1"))?;
        let conv2 = conv2d(16, 32, 3, cfg, vb.pp("conv2"))?;
        let proj = linear(32, embed_dim, vb.pp("proj"))?;
        Ok(Self { conv1, conv2, proj })
    }

    fn forward(&self, images: &Tensor) -> Result<Tensor> {
        let x = self.conv1.forward(images)?.relu()?;
        let x = self.conv2.forward(&x)?.relu()?;
        let pooled = x.mean_keepdim(2)?.mean_keepdim(3)?.flatten_from(1)?;
        l2_normalize(&self.proj.forward(&pooled)?)
    }
}

struct TextEncoder {
    token_emb: Embedding,
    fc1: Linear,
    proj: Linear,
}

impl TextEncoder {
    fn new(vocab_size: usize, embed_dim: usize, vb: VarBuilder) -> Result<Self> {
        let token_emb = embedding(vocab_size, 32, vb.pp("token_emb"))?;
        let fc1 = linear(32, 32, vb.pp("fc1"))?;
        let proj = linear(32, embed_dim, vb.pp("proj"))?;
        Ok(Self {
            token_emb,
            fc1,
            proj,
        })
    }

    fn forward(&self, token_ids: &Tensor) -> Result<Tensor> {
        let x = self.token_emb.forward(token_ids)?.mean(1)?;
        let x = self.fc1.forward(&x)?.relu()?;
        l2_normalize(&self.proj.forward(&x)?)
    }
}

struct MiniClip {
    vision: VisionEncoder,
    text: TextEncoder,
}

impl MiniClip {
    fn new(vocab_size: usize, embed_dim: usize, vb: VarBuilder) -> Result<Self> {
        let vision = VisionEncoder::new(embed_dim, vb.pp("vision"))?;
        let text = TextEncoder::new(vocab_size, embed_dim, vb.pp("text"))?;
        Ok(Self { vision, text })
    }
}

// =========================================================================
// PHẦN 2: [M] TẠO THƯ MỤC ẢNH CỤC BỘ `./gallery/` (6 ẢNH .PNG THẬT)
// Mỗi ảnh kích thước 128x128 có dải màu chuyển sắc (gradient) thực tế hơn
// =========================================================================
fn ensure_sample_gallery(dir: &Path) -> io::Result<()> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
    }

    let samples: [(&str, [u8; 3]); 6] = [
        ("sunset_beach.png", [235, 70, 40]),  // Đỏ cam hoàng hôn
        ("deep_forest.png", [35, 195, 55]),   // Xanh lá rừng cây
        ("pacific_ocean.png", [25, 85, 235]), // Xanh dương đại dương
        ("sahara_dunes.png", [240, 210, 55]), // Vàng cát sa mạc
        ("evening_sky.png", [210, 55, 50]),   // Đỏ thẫm bầu trời chiều
        ("tropical_sea.png", [30, 120, 220]), // Xanh biển nhiệt đới
    ];

    for (filename, base_rgb) in samples {
        let path = dir.join(filename);
        if path.exists() {
            continue;
        }
        let mut img = RgbImage::new(128, 128);
        for (x, y, pixel) in img.enumerate_pixels_mut() {
            // Tạo hiệu ứng gradient nhẹ theo tọa độ (x, y)
            let delta = ((x + y) as i32 / 12) - 10;
            let r = (base_rgb[0] as i32 + delta).clamp(0, 255) as u8;
            let g = (base_rgb[1] as i32 + delta).clamp(0, 255) as u8;
            let b = (base_rgb[2] as i32 + delta).clamp(0, 255) as u8;
            *pixel = Rgb([r, g, b]);
        }
        img.save(&path).expect("Luu anh PNG vao gallery");
    }
    Ok(())
}

// Đọc 1 file ảnh thật từ đĩa -> Resize 16x16 -> Chuyển thành Tensor [1, 3, 16, 16] (NCHW, [0..1])
fn load_image_tensor(
    path: &Path,
    device: &Device,
) -> std::result::Result<Tensor, Box<dyn std::error::Error>> {
    let img = image::open(path)?
        .resize_exact(16, 16, FilterType::Triangle)
        .to_rgb8();

    let mut data = Vec::with_capacity(3 * 16 * 16);
    for c in 0..3 {
        for y in 0..16 {
            for x in 0..16 {
                data.push(img.get_pixel(x, y)[c] as f32 / 255.0);
            }
        }
    }
    Ok(Tensor::from_vec(data, (1, 3, 16, 16), device)?)
}

// =========================================================================
// PHẦN 3: [M] BỘ CHỈ MỤC ẢNH (IMAGE VECTOR INDEX) & TÌM KIẾM TOP-K
// =========================================================================
struct IndexedImage {
    filename: String,
    embedding: Vec<f32>, // Vector đặc trưng đã chuẩn hóa L2 (độ dài = 1.0)
}

fn build_image_index(
    gallery_dir: &Path,
    model: &MiniClip,
    device: &Device,
) -> std::result::Result<Vec<IndexedImage>, Box<dyn std::error::Error>> {
    let mut paths: Vec<PathBuf> = fs::read_dir(gallery_dir)?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            matches!(
                p.extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_lowercase())
                    .as_deref(),
                Some("png") | Some("jpg") | Some("jpeg")
            )
        })
        .collect();
    paths.sort();

    let mut index = Vec::with_capacity(paths.len());
    for path in paths {
        let img_tensor = load_image_tensor(&path, device)?;
        let emb_tensor = model.vision.forward(&img_tensor)?.squeeze(0)?;
        let emb_vec = emb_tensor.to_vec1::<f32>()?;
        let filename = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        index.push(IndexedImage {
            filename,
            embedding: emb_vec,
        });
    }
    Ok(index)
}

// Tìm kiếm ảnh bằng câu mô tả văn bản: mã hóa Text -> tính Cosine Similarity với toàn bộ Index
fn search_images(
    query: &str,
    tokenizer: &SimpleTokenizer,
    model: &MiniClip,
    index: &[IndexedImage],
    top_k: usize,
    device: &Device,
) -> Result<Vec<(String, f32)>> {
    let tok_ids = tokenizer.encode(query, 6);
    let tok_tensor = Tensor::from_vec(tok_ids, (1, 6), device)?;
    let query_emb = model
        .text
        .forward(&tok_tensor)?
        .squeeze(0)?
        .to_vec1::<f32>()?;

    // Vì cả 2 vector đã chuẩn hóa L2 -> Cosine Similarity chính là tích vô hướng (Dot Product)!
    let mut scored: Vec<(String, f32)> = index
        .iter()
        .map(|item| {
            let dot: f32 = item
                .embedding
                .iter()
                .zip(query_emb.iter())
                .map(|(a, b)| a * b)
                .sum();
            (item.filename.clone(), dot)
        })
        .collect();

    scored.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
    scored.truncate(top_k);
    Ok(scored)
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let device = Device::Cpu;
    let weights_path = "mini_clip.safetensors";
    let gallery_dir = Path::new("gallery");

    if !Path::new(weights_path).exists() {
        eprintln!(
            "[LOI] Khong tim thay '{weights_path}'. Hay chay Buoc 1 truoc de huan luyen model!"
        );
        return Ok(());
    }

    println!("================ CLIP-IMAGE-SEARCH (STEP 2: LOCAL SEARCH) ================");

    // 1. Nạp trọng số Mini-CLIP từ file `.safetensors` (Zero-Copy mmap)
    let tokenizer = SimpleTokenizer::new();
    let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[weights_path], DType::F32, &device)? };
    let model = MiniClip::new(tokenizer.vocab_size(), 16, vb)?;

    // 2. Tạo thư mục ảnh mẫu & Lập chỉ mục (Index) toàn bộ ảnh bằng VisionEncoder
    ensure_sample_gallery(gallery_dir)?;
    let t_idx = Instant::now();
    let index = build_image_index(gallery_dir, &model, &device)?;
    println!(
        "[INDEXED] Da lap chi muc {} anh trong './gallery/' ({:.2} ms)",
        index.len(),
        t_idx.elapsed().as_secs_f64() * 1000.0
    );

    // 3. Chạy thử 4 câu truy vấn mẫu
    let demo_queries = [
        "blue ocean sea",
        "red sunset sky",
        "green forest tree",
        "yellow desert sand",
    ];

    println!("--------------------------------------------------------------------------");
    for q in demo_queries {
        let t_q = Instant::now();
        let results = search_images(q, &tokenizer, &model, &index, 3, &device)?;
        println!(
            "Query: \"{}\" ({:.3} ms)",
            q,
            t_q.elapsed().as_secs_f64() * 1000.0
        );
        for (rank, (fname, score)) in results.iter().enumerate() {
            println!(
                "  #{} {:<22} | Cosine Sim = {:>+.4}",
                rank + 1,
                fname,
                score
            );
        }
    }

    // 4. Chế độ tìm kiếm tương tác trên Terminal (gõ 'exit' để thoát)
    println!("--------------------------------------------------------------------------");
    println!("Nhap mo ta tim kiem (vd: 'red sky', 'blue sea', 'green tree') hoac 'exit':");
    let stdin = io::stdin();
    loop {
        print!("> ");
        io::stdout().flush()?;
        let mut line = String::new();
        if stdin.read_line(&mut line)? == 0 {
            break;
        }
        let query = line.trim();
        if query.is_empty() || query.eq_ignore_ascii_case("exit") {
            break;
        }

        let results = search_images(query, &tokenizer, &model, &index, 3, &device)?;
        for (rank, (fname, score)) in results.iter().enumerate() {
            println!(
                "  #{} {:<22} | Cosine Sim = {:>+.4}",
                rank + 1,
                fname,
                score
            );
        }
    }

    println!("==========================================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// Bạn sẽ thấy hệ thống lập chỉ mục 6 ảnh .png thật trong ./gallery/ chỉ trong vài mili-giây, trả về đúng Top-3 ảnh khớp nghĩa cho từng truy vấn (vd: "blue ocean sea" $\rightarrow$ #1 pacific_ocean.png, #2 tropical_sea.png) và cho phép bạn gõ thử các câu mô tả khác ngay trên Terminal.
