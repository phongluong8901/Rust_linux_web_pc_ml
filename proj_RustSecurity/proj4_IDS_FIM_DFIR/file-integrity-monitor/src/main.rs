// Sang Bước 2 (bước cuối của file-integrity-monitor): bổ sung chế độ watch giám sát thời gian thực bằng crate notify — tự động bắt sự kiện tạo/sửa/xóa/đổi quyền từ nhân hệ điều hành, băm lại BLAKE3 tức thì, đối chiếu với baseline SQLite và phát cảnh báo ngay lập tức (có chuẩn hóa đường dẫn \\?\ trên Windows để khớp chính xác cả khi tệp đã bị xóa).

use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher}; // [M]
use rusqlite::{params, Connection};
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel; // [M] Kênh nhận sự kiện từ luồng notify
use walkdir::WalkDir;

const DB_PATH: &str = "fim_baseline.db";

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileRecord {
    hash: String,
    size: u64,
    readonly: bool,
}

// [M] Bỏ tiền tố UNC `\\?\` của Windows khi gọi fs::canonicalize để khớp với đường dẫn từ notify
fn strip_verbatim(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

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

fn snapshot_directory(root_dir: &Path) -> Result<BTreeMap<String, FileRecord>, Box<dyn Error>> {
    let canonical_root = strip_verbatim(&fs::canonicalize(root_dir)?);
    let mut map = BTreeMap::new();

    for entry in WalkDir::new(&canonical_root)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.file_name().and_then(|n| n.to_str()) == Some(DB_PATH) {
            continue;
        }

        let rel = path
            .strip_prefix(&canonical_root)?
            .to_string_lossy()
            .replace('\\', "/");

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

// [M] Tách hàm nạp baseline từ SQLite để dùng chung cho cả `scan` và `watch`
fn load_baseline() -> Result<(String, String, BTreeMap<String, FileRecord>), Box<dyn Error>> {
    let conn = Connection::open(DB_PATH)?;
    let (root_dir, base_merkle): (String, String) = conn
        .query_row(
            "SELECT root_dir, merkle_root FROM fim_meta WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "Chua co baseline! Hay chay 'cargo run -- init <thu_muc>' truoc.")?;

    let mut baseline: BTreeMap<String, FileRecord> = BTreeMap::new();
    let mut stmt = conn.prepare("SELECT rel_path, blake3_hash, size, readonly FROM fim_files")?;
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

    Ok((root_dir, base_merkle, baseline))
}

// =========================================================================
// 1. INIT: Tạo baseline BLAKE3 + Merkle Root
// =========================================================================
fn cmd_init(target_dir: &str) -> Result<(), Box<dyn Error>> {
    let target_path = PathBuf::from(target_dir);
    if !target_path.is_dir() {
        return Err(format!("Thu muc '{target_dir}' khong ton tai!").into());
    }

    let snapshot = snapshot_directory(&target_path)?;
    let merkle_root = compute_merkle_root(&snapshot);
    let abs_root = strip_verbatim(&fs::canonicalize(&target_path)?)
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
// 2. SCAN: Kiểm toán đối chiếu toàn bộ thư mục với baseline
// =========================================================================
fn cmd_scan() -> Result<(), Box<dyn Error>> {
    let (root_dir, base_merkle, baseline) = load_baseline()?;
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

// =========================================================================
// 3. [M] WATCH: Giám sát thời gian thực bằng notify + đối chiếu BLAKE3 tức thì
// =========================================================================
fn inspect_realtime_path(
    root_path: &Path,
    event_path: &Path,
    baseline: &BTreeMap<String, FileRecord>,
) {
    if event_path.file_name().and_then(|n| n.to_str()) == Some(DB_PATH) {
        return;
    }

    let clean_path = strip_verbatim(event_path);
    let Ok(rel_os) = clean_path.strip_prefix(root_path) else {
        return;
    };
    let rel = rel_os.to_string_lossy().replace('\\', "/");
    if rel.is_empty() {
        return;
    }

    // Trường hợp 1: Tệp không còn tồn tại trên đĩa -> đã bị xóa hoặc đổi tên đi nơi khác
    if !clean_path.exists() {
        if baseline.contains_key(&rel) {
            println!("[REALTIME ALERT][DELETED]      {rel}");
        }
        return;
    }

    // Bỏ qua sự kiện trên thư mục
    if !clean_path.is_file() {
        return;
    }

    // Trường hợp 2: Tệp tồn tại -> băm lại BLAKE3 và đối chiếu với baseline
    let Ok(meta) = fs::metadata(&clean_path) else {
        return;
    };
    let Ok(curr_hash) = hash_file_blake3(&clean_path) else {
        return;
    };
    let curr_ro = meta.permissions().readonly();

    match baseline.get(&rel) {
        None => {
            println!(
                "[REALTIME ALERT][ADDED]        {rel} ({} B | hash: {}..)",
                meta.len(),
                &curr_hash[..12]
            );
        }
        Some(base_rec) => {
            if curr_hash != base_rec.hash {
                println!(
                    "[REALTIME ALERT][MODIFIED]     {rel} (size: {} -> {} B | hash: {}.. -> {}..)",
                    base_rec.size,
                    meta.len(),
                    &base_rec.hash[..12],
                    &curr_hash[..12]
                );
            } else if curr_ro != base_rec.readonly {
                println!(
                    "[REALTIME ALERT][PERM_CHANGED] {rel} (readonly: {} -> {})",
                    base_rec.readonly, curr_ro
                );
            }
        }
    }
}

fn cmd_watch() -> Result<(), Box<dyn Error>> {
    let (root_dir, base_merkle, baseline) = load_baseline()?;
    let root_path = strip_verbatim(Path::new(&root_dir));

    let (tx, rx) = channel::<notify::Result<Event>>();
    let mut watcher = RecommendedWatcher::new(tx, Config::default())?;
    watcher.watch(&root_path, RecursiveMode::Recursive)?;

    println!(
        "[FIM WATCH] Dang giam sat thoi gian thuc: {}",
        root_path.display()
    );
    println!("  Baseline Merkle Root: {base_merkle}");
    println!("  Nhan Ctrl+C de dung...\n");

    for res in rx {
        match res {
            Ok(event) => {
                for path in &event.paths {
                    inspect_realtime_path(&root_path, path, &baseline);
                }
            }
            Err(e) => eprintln!("[WATCH ERR] {e}"),
        }
    }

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
        "watch" => cmd_watch()?,
        _ => {
            println!("file-integrity-monitor v2 - BLAKE3 + Merkle Root + SQLite + Realtime Watch");
            println!("Cach dung:");
            println!("  1) Tao baseline      : cargo run -- init <thu_muc>");
            println!("  2) Kiem toan tinh    : cargo run -- scan");
            println!("  3) Giam sat realtime : cargo run -- watch");
        }
    }
    Ok(())
}

// 3. Chạy và kiểm chứng trên 2 cửa sổ PowerShell
// Terminal 1 (Khởi tạo lại baseline sạch và bật chế độ giám sát thời gian thực):
// cargo run -- init .\watch_lab
// cargo run -- watch
// Terminal 2 (Thử sửa, tạo mới, đổi quyền và xóa tệp trong .\watch_lab):
// "tampered_config=true" | Set-Content .\watch_lab\app.conf
// "dropper_bin" | Set-Content .\watch_lab\dropper.exe
// Remove-Item .\watch_lab\dropper.exe
// (Quan sát Terminal 1 lập tức bắn các dòng [REALTIME ALERT][MODIFIED], [ADDED], [DELETED].)
