use rusqlite::{params, Connection};
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const DB_PATH: &str = "fim_baseline.db";

// Thông tin toàn vẹn của 1 tệp trong thư mục được giám sát
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileRecord {
    hash: String,
    size: u64,
    readonly: bool,
}

// Băm nội dung tệp theo luồng (streaming 64 KB) bằng BLAKE3 -> không ngốn RAM với tệp lớn
fn hash_file_blake3(path: &Path) -> Result<String, Box<dyn Error>> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

// Quét toàn bộ thư mục mục tiêu và trả về BTreeMap (tự sắp xếp theo đường dẫn tương đối)
fn snapshot_directory(root_dir: &Path) -> Result<BTreeMap<String, FileRecord>, Box<dyn Error>> {
    let canonical_root = fs::canonicalize(root_dir)?;
    let mut map = BTreeMap::new();

    for entry in WalkDir::new(&canonical_root)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        // Bỏ qua chính file DB baseline nếu nằm trong thư mục đang quét
        if path.file_name().and_then(|n| n.to_str()) == Some(DB_PATH) {
            continue;
        }

        let rel = path
            .strip_prefix(&canonical_root)?
            .to_string_lossy()
            .replace('\\', "/"); // Chuẩn hóa dấu '/' đồng nhất giữa Windows & Linux

        let meta = fs::metadata(path)?;
        let hash = hash_file_blake3(path)?;
        let record = FileRecord {
            hash,
            size: meta.len(),
            readonly: meta.permissions().readonly(),
        };
        map.insert(rel, record);
    }

    Ok(map)
}

// Tính Merkle Root cho toàn bộ thư mục từ danh sách tệp đã sắp xếp (BTreeMap)
// Chỉ cần 1 bit của bất kỳ tệp nào (hoặc quyền readonly) thay đổi -> Merkle Root đổi hoàn toàn
fn compute_merkle_root(files: &BTreeMap<String, FileRecord>) -> String {
    let mut hasher = blake3::Hasher::new();
    for (rel_path, rec) in files {
        let leaf = format!(
            "{rel_path}|{}|{}|{}\n",
            rec.hash, rec.size, rec.readonly as u8
        );
        hasher.update(leaf.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

// =========================================================================
// 1. INIT: Tạo baseline BLAKE3 + Merkle Root cho thư mục mục tiêu
// =========================================================================
fn cmd_init(target_dir: &str) -> Result<(), Box<dyn Error>> {
    let target_path = PathBuf::from(target_dir);
    if !target_path.is_dir() {
        return Err(format!("Thu muc '{target_dir}' khong ton tai!").into());
    }

    let snapshot = snapshot_directory(&target_path)?;
    let merkle_root = compute_merkle_root(&snapshot);
    let abs_root = fs::canonicalize(&target_path)?
        .to_string_lossy()
        .to_string();

    let mut conn = Connection::open(DB_PATH)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS fim_meta (
            id          INTEGER PRIMARY KEY CHECK (id = 1),
            root_dir    TEXT NOT NULL,
            merkle_root TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS fim_files (
            rel_path    TEXT PRIMARY KEY,
            blake3_hash TEXT NOT NULL,
            size        INTEGER NOT NULL,
            readonly    INTEGER NOT NULL
        );
        DELETE FROM fim_meta;
        DELETE FROM fim_files;",
    )?;

    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO fim_meta (id, root_dir, merkle_root) VALUES (1, ?1, ?2)",
        params![abs_root, merkle_root],
    )?;

    for (rel, rec) in &snapshot {
        tx.execute(
            "INSERT INTO fim_files (rel_path, blake3_hash, size, readonly)
             VALUES (?1, ?2, ?3, ?4)",
            params![rel, rec.hash, rec.size as i64, rec.readonly as i64],
        )?;
    }
    tx.commit()?;

    println!("[FIM INIT OK] Da luu baseline vao '{DB_PATH}'");
    println!("  Thu muc     : {abs_root}");
    println!("  So tep      : {}", snapshot.len());
    println!("  Merkle Root : {merkle_root}");
    Ok(())
}

// =========================================================================
// 2. SCAN: Quét lại thư mục và đối chiếu từng tệp với SQLite baseline
// =========================================================================
fn cmd_scan() -> Result<(), Box<dyn Error>> {
    let conn = Connection::open(DB_PATH)?;
    let (root_dir, base_merkle): (String, String) = conn
        .query_row(
            "SELECT root_dir, merkle_root FROM fim_meta WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "Chua co baseline! Hay chay 'cargo run -- init <thu_muc>' truoc.")?;

    let mut baseline: BTreeMap<String, FileRecord> = BTreeMap::new();
    {
        let mut stmt =
            conn.prepare("SELECT rel_path, blake3_hash, size, readonly FROM fim_files")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                FileRecord {
                    hash: r.get(1)?,
                    size: r.get::<_, i64>(2)? as u64,
                    readonly: r.get::<_, i64>(3)? != 0,
                },
            ))
        })?;
        for row in rows {
            let (k, v) = row?;
            baseline.insert(k, v);
        }
    }

    let current = snapshot_directory(Path::new(&root_dir))?;
    let curr_merkle = compute_merkle_root(&current);

    println!("[FIM SCAN] Thu muc: {root_dir}");
    if curr_merkle == base_merkle {
        println!("  [OK] TOAN VEN 100%! Merkle Root khop hoan toan: {curr_merkle}");
        return Ok(());
    }

    println!("  [ALERT] MERKLE ROOT DA THAY DOI!");
    println!("    Baseline : {base_merkle}");
    println!("    Hien tai : {curr_merkle}\n");

    let mut anomalies = 0;

    // 1. Kiểm tra tệp bị sửa nội dung, đổi quyền hoặc bị xóa
    for (path, base_rec) in &baseline {
        match current.get(path) {
            None => {
                anomalies += 1;
                println!("  [DELETED]      {path}");
            }
            Some(curr_rec) => {
                if curr_rec.hash != base_rec.hash {
                    anomalies += 1;
                    println!(
                        "  [MODIFIED]     {path} (size: {} -> {} B | hash: {}.. -> {}..)",
                        base_rec.size,
                        curr_rec.size,
                        &base_rec.hash[..12],
                        &curr_rec.hash[..12]
                    );
                } else if curr_rec.readonly != base_rec.readonly {
                    anomalies += 1;
                    println!(
                        "  [PERM_CHANGED] {path} (readonly: {} -> {})",
                        base_rec.readonly, curr_rec.readonly
                    );
                }
            }
        }
    }

    // 2. Kiểm tra tệp mới được thêm vào trái phép
    for (path, curr_rec) in &current {
        if !baseline.contains_key(path) {
            anomalies += 1;
            println!(
                "  [ADDED]        {path} ({} B | hash: {}..)",
                curr_rec.size,
                &curr_rec.hash[..12]
            );
        }
    }

    println!("\n[TONG KET] Phat hien {anomalies} thay doi bat thuong.");
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");

    match cmd {
        "init" => {
            let dir = args
                .get(1)
                .ok_or("Cach dung: cargo run -- init <thu_muc_can_giam_sat>")?;
            cmd_init(dir)?;
        }
        "scan" => cmd_scan()?,
        _ => {
            println!(
                "file-integrity-monitor - Giam sat toan ven tep (BLAKE3 + Merkle Root + SQLite)"
            );
            println!("Cach dung:");
            println!("  1) Tao baseline : cargo run -- init <thu_muc>");
            println!("  2) Kiem toan    : cargo run -- scan");
        }
    }
    Ok(())
}

// 4. Chạy và kiểm tra trên PowerShell
// # 1. Tạo 1 thư mục thử nghiệm với 2 tệp cấu hình
// New-Item -ItemType Directory -Force .\watch_lab | Out-Null
// "port=8443`nmode=strict" | Set-Content .\watch_lab\app.conf
// "admin:hash_123" | Set-Content .\watch_lab\users.db

// # 2. Khởi tạo baseline BLAKE3 + Merkle Root
// cargo run -- init .\watch_lab

// # 3. Quét ngay -> báo TOAN VEN 100%
// cargo run -- scan

// # 4. Giả lập kẻ tấn công sửa file, đổi quyền readonly và chèn thêm backdoor
// "port=8443`nmode=insecure" | Set-Content .\watch_lab\app.conf
// (Get-Item .\watch_lab\users.db).IsReadOnly = $true
// "backdoor_payload" | Set-Content .\watch_lab\evil.ps1

// # 5. Quét lại -> phát hiện đủ [MODIFIED], [PERM_CHANGED], [ADDED]
// cargo run -- scan
