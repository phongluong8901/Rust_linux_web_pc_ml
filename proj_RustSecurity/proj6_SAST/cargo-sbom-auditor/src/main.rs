use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::fs;
use std::path::Path;

// =========================================================================
// 1. CẤU TRÚC ĐỌC CARGO.LOCK (TOML)
// =========================================================================
#[derive(Debug, Deserialize)]
struct CargoLock {
    #[serde(default)]
    package: Vec<LockPackage>,
}

#[derive(Debug, Deserialize)]
struct LockPackage {
    name: String,
    version: String,
    source: Option<String>,
    checksum: Option<String>,
}

// =========================================================================
// 2. CẤU TRÚC SBOM CHUẨN CYCLONEDX 1.5 (RÚT GỌN)
// =========================================================================
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CycloneDxBom {
    bom_format: &'static str,
    spec_version: &'static str,
    version: u32,
    metadata: BomMetadata,
    components: Vec<BomComponent>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BomMetadata {
    source_file: String,
    lockfile_sha256: String,
    total_components: usize,
}

#[derive(Debug, Serialize)]
struct BomComponent {
    #[serde(rename = "type")]
    comp_type: &'static str,
    name: String,
    version: String,
    purl: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hashes: Option<Vec<BomHash>>,
}

#[derive(Debug, Serialize)]
struct BomHash {
    alg: &'static str,
    content: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn build_sbom(lock_path: &Path) -> Result<(CargoLock, CycloneDxBom), Box<dyn Error>> {
    let raw = fs::read_to_string(lock_path)?;
    let lock_hash = sha256_hex(raw.as_bytes());
    let lock: CargoLock = toml::from_str(&raw)?;

    let components: Vec<BomComponent> = lock
        .package
        .iter()
        .map(|pkg| {
            let purl = format!("pkg:cargo/{}@{}", pkg.name, pkg.version);
            let hashes = pkg.checksum.as_ref().map(|c| {
                vec![BomHash {
                    alg: "SHA-256",
                    content: c.clone(),
                }]
            });
            BomComponent {
                comp_type: "library",
                name: pkg.name.clone(),
                version: pkg.version.clone(),
                purl,
                hashes,
            }
        })
        .collect();

    let bom = CycloneDxBom {
        bom_format: "CycloneDX",
        spec_version: "1.5",
        version: 1,
        metadata: BomMetadata {
            source_file: lock_path.to_string_lossy().replace('\\', "/"),
            lockfile_sha256: lock_hash,
            total_components: components.len(),
        },
        components,
    };

    Ok((lock, bom))
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let lock_file = args.first().map(String::as_str).unwrap_or("Cargo.lock");
    let out_file = args.get(1).map(String::as_str).unwrap_or("sbom.cdx.json");

    let lock_path = Path::new(lock_file);
    if !lock_path.is_file() {
        return Err(format!(
            "Khong tim thay '{}'. Hay chay 'cargo build' truoc hoac truyen duong dan Cargo.lock.",
            lock_path.display()
        )
        .into());
    }

    let (lock, bom) = build_sbom(lock_path)?;

    // 1. Xuất tệp CycloneDX SBOM JSON
    let json_text = serde_json::to_string_pretty(&bom)?;
    fs::write(out_file, &json_text)?;

    // 2. Thống kê các crate bị kéo vào nhiều phiên bản khác nhau (Duplicate Dependencies)
    let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut external_count = 0usize;
    for pkg in &lock.package {
        if pkg.source.is_some() {
            external_count += 1;
        }
        by_name
            .entry(pkg.name.clone())
            .or_default()
            .push(pkg.version.clone());
    }

    let duplicates: Vec<(&String, &Vec<String>)> = by_name
        .iter()
        .filter(|(_, versions)| versions.len() > 1)
        .collect();

    println!("================ CARGO SBOM AUDITOR ================");
    println!("Lockfile       : {}", bom.metadata.source_file);
    println!("Lockfile SHA256: {}", bom.metadata.lockfile_sha256);
    println!(
        "Components     : {} tong ({} external crates)",
        bom.metadata.total_components, external_count
    );
    println!("SBOM Output    : {out_file} (CycloneDX 1.5)");
    println!("----------------------------------------------------");

    if duplicates.is_empty() {
        println!("[OK] Khong co crate nao bi trung lap phien ban.");
    } else {
        println!(
            "[WARN] Phat hien {} crate bi keo vao nhieu phien ban:",
            duplicates.len()
        );
        for (name, versions) in duplicates {
            println!("  - {name:<24} -> {}", versions.join(", "));
        }
    }
    println!("====================================================");
    Ok(())
}
