// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use std::env; // Đọc tham số dòng lệnh (đường dẫn thư mục và cờ --dry-run)
use std::fs; // Tạo thư mục con (create_dir_all) và di chuyển file (rename)
use std::io; // Kiểu lỗi vào/ra chuẩn (io::Result)
use std::path::{Path, PathBuf}; // Xử lý đường dẫn file đa nền tảng (Windows \ và Linux /)
use walkdir::WalkDir; // Bộ duyệt thư mục

// --- 2. HÀM PHÂN LOẠI FILE THEO ĐUÔI MỞ RỘNG ---

// Nhận vào đường dẫn file -> trả về tên thư mục đích tương ứng
fn classify_file(path: &Path) -> &'static str {
    // Lấy đuôi mở rộng (vd: "PNG") và đổi về chữ thường ("png") để so sánh đồng nhất
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    // Đối chiếu đuôi mở rộng với các nhóm thư mục
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" => "Images",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" => "Docs",
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" => "Archives",
        "exe" | "msi" | "dmg" | "deb" | "rpm" | "appimage" => "Installers",
        "mp3" | "wav" | "flac" | "mp4" | "mkv" | "avi" | "mov" => "Media",
        "rs" | "py" | "js" | "ts" | "html" | "css" | "json" | "toml" | "yaml" | "yml" => "Code",
        _ => "Others", // Các đuôi lạ hoặc file không có đuôi -> gom vào Others
    }
}

// --- 3. HÀM TẠO ĐƯỜNG DẪN ĐÍCH AN TOÀN (CHỐNG GHI ĐÈ FILE TRÙNG TÊN) ---

// Nếu `Images/anh.png` đã tồn tại -> tự đổi thành `Images/anh (1).png`, `anh (2).png`...
fn unique_dest_path(dest_dir: &Path, file_name: &Path) -> PathBuf {
    let initial = dest_dir.join(file_name);
    if !initial.exists() {
        return initial; // Chưa trùng tên -> dùng luôn đường dẫn gốc
    }

    // Tách phần tên gốc ("anh") và phần đuôi ("png")
    let stem = file_name
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = file_name.extension().and_then(|e| e.to_str());

    // Thử lần lượt (1), (2), (3)... cho đến khi tìm được tên chưa tồn tại
    let mut counter = 1_u32;
    loop {
        let candidate_name = match ext {
            Some(e) => format!("{stem} ({counter}).{e}"),
            None => format!("{stem} ({counter})"),
        };
        let candidate = dest_dir.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
        counter += 1;
    }
}

// --- 4. HÀM QUÉT VÀ PHÂN LOẠI THƯ MỤC ---

fn organize_dir(target_dir: &Path, dry_run: bool) -> io::Result<()> {
    let mut moved_count = 0_usize; // Đếm số file đã xử lý

    // `min_depth(1)` bỏ qua chính thư mục gốc; `max_depth(1)` chỉ quét tầng ngoài cùng
    // (không chui vào các thư mục con như Images/, Docs/ để tránh di chuyển lặp)
    for entry in WalkDir::new(target_dir)
        .min_depth(1)
        .max_depth(1)
        .into_iter()
        .filter_map(Result::ok)
    // Bỏ qua các mục không đọc được quyền truy cập
    {
        // Chỉ xử lý file thường, bỏ qua thư mục con
        if !entry.file_type().is_file() {
            continue;
        }

        let src_path = entry.path();
        let Some(file_name) = src_path.file_name() else {
            continue;
        };

        // Xác định thư mục đích (vd: ./test_downloads/Images)
        let category = classify_file(src_path);
        let dest_dir = target_dir.join(category);
        let dest_path = unique_dest_path(&dest_dir, Path::new(file_name));

        if dry_run {
            // Chế độ chạy thử: chỉ in dự kiến, không đụng vào ổ đĩa
            println!(
                "[DRY-RUN] {}  --->  {}/{}",
                file_name.to_string_lossy(),
                category,
                dest_path.file_name().unwrap_or_default().to_string_lossy()
            );
        } else {
            // Tạo thư mục phân loại nếu chưa có rồi di chuyển file vào đó
            fs::create_dir_all(&dest_dir)?;
            fs::rename(src_path, &dest_path)?;
            println!(
                "[MOVED]   {}  --->  {}/{}",
                file_name.to_string_lossy(),
                category,
                dest_path.file_name().unwrap_or_default().to_string_lossy()
            );
        }

        moved_count += 1;
    }

    println!(
        "\nHoan tat ({}): {} file.",
        if dry_run {
            "che do xem truoc"
        } else {
            "da di chuyen"
        },
        moved_count
    );
    Ok(())
}

// --- 5. HÀM MAIN ĐỌC THAM SỐ VÀ CHẠY ---

fn main() -> io::Result<()> {
    let args: Vec<String> = env::args().collect();

    // Kiểm tra xem người dùng có truyền cờ `--dry-run` hay không
    let dry_run = args.iter().any(|a| a == "--dry-run");

    // Lấy đường dẫn thư mục cần dọn (tham số đầu tiên không bắt đầu bằng "--")
    let target = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .map(PathBuf::from);

    let Some(target_dir) = target else {
        eprintln!("Cach dung: cargo run -- <duong_dan_thu_muc> [--dry-run]");
        eprintln!("Vi du:     cargo run -- ./test_downloads --dry-run");
        return Ok(());
    };

    if !target_dir.is_dir() {
        eprintln!(
            "Loi: '{}' khong phai la thu muc hop le.",
            target_dir.display()
        );
        return Ok(());
    }

    organize_dir(&target_dir, dry_run)
}

// 4. Tạo thư mục giả lập để test an toàn
// Đừng chạy thẳng vào Downloads thật ngay — tạo 1 thư mục test_downloads có sẵn vài file giả để kiểm tra trước:

// PowerShell

// mkdir test_downloads
// New-Item test_downloads\anh1.png, test_downloads\baocao.pdf, test_downloads\setup.exe, test_downloads\code.rs, test_downloads\backup.zip, test_downloads\linhtinh.xyz | Out-Null
// Chạy thử xem trước (--dry-run):

// PowerShell

// cargo run -- ./test_downloads --dry-run
// Chạy di chuyển thật:

// PowerShell

// cargo run -- ./test_downloads
// Get-ChildItem ./test_downloads -Recurse
// Thử tạo thêm 1 file anh1.png nữa rồi chạy lại để xem cơ chế chống trùng tên tự đổi thành Images/anh1 (1).png:

// PowerShell

// New-Item test_downloads\anh1.png | Out-Null
// cargo run -- ./test_downloads
