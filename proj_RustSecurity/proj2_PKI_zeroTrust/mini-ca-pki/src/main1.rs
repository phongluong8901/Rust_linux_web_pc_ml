use rcgen::{
    date_time_ymd, BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose, SanType, PKCS_ED25519,
};
use std::env;
use std::error::Error;
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use x509_parser::prelude::*;

const PKI_DIR: &str = "pki_out";

// =========================================================================
// 1. INIT-PKI: Tạo hệ thống CA nội bộ 3 tầng (Root -> Intermediate -> Leaf)
// =========================================================================
fn cmd_init_pki(leaf_domain: &str) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(PKI_DIR)?;

    // --- TẦNG 1: ROOT CA (Tự ký, thời hạn dài 10 năm, quyền ký CA con) ---
    let root_key = KeyPair::generate_for(&PKCS_ED25519)?;
    let mut root_params = CertificateParams::default();
    root_params
        .distinguished_name
        .push(DnType::CommonName, "RustSec Lab Root CA");
    root_params
        .distinguished_name
        .push(DnType::OrganizationName, "RustSec Lab");
    root_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    root_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    root_params.not_before = date_time_ymd(2026, 1, 1);
    root_params.not_after = date_time_ymd(2036, 1, 1);

    let root_cert = root_params.self_signed(&root_key)?;

    // --- TẦNG 2: INTERMEDIATE CA (Được Root CA ký, pathlen=0 -> chỉ ký được Leaf) ---
    let inter_key = KeyPair::generate_for(&PKCS_ED25519)?;
    let mut inter_params = CertificateParams::default();
    inter_params
        .distinguished_name
        .push(DnType::CommonName, "RustSec Lab Intermediate CA");
    inter_params
        .distinguished_name
        .push(DnType::OrganizationName, "RustSec Lab");
    // Constrained(0): không cho phép Intermediate CA này ký thêm CA con nào khác
    inter_params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    inter_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    inter_params.not_before = date_time_ymd(2026, 1, 1);
    inter_params.not_after = date_time_ymd(2031, 1, 1);

    let inter_cert = inter_params.signed_by(&inter_key, &root_cert, &root_key)?;

    // --- TẦNG 3: LEAF CERT (Được Intermediate CA ký, không phải CA, có SAN + EKU) ---
    let leaf_key = KeyPair::generate_for(&PKCS_ED25519)?;
    let mut leaf_params = CertificateParams::default();
    leaf_params
        .distinguished_name
        .push(DnType::CommonName, leaf_domain);
    leaf_params.is_ca = IsCa::NoCa;
    leaf_params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    leaf_params.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ];
    leaf_params.subject_alt_names = vec![
        SanType::DnsName(leaf_domain.try_into()?),
        SanType::DnsName("localhost".try_into()?),
        SanType::IpAddress(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))),
    ];
    leaf_params.not_before = date_time_ymd(2026, 1, 1);
    leaf_params.not_after = date_time_ymd(2027, 1, 1);

    let leaf_cert = leaf_params.signed_by(&leaf_key, &inter_cert, &inter_key)?;

    // Xuất đầy đủ PEM (dạng text Base64), DER (dạng nhị phân ASN.1) và fullchain.pem
    let out = Path::new(PKI_DIR);
    fs::write(out.join("root.pem"), root_cert.pem())?;
    fs::write(out.join("root.der"), root_cert.der().as_ref())?;
    fs::write(out.join("root.key"), root_key.serialize_pem())?;

    fs::write(out.join("intermediate.pem"), inter_cert.pem())?;
    fs::write(out.join("intermediate.der"), inter_cert.der().as_ref())?;
    fs::write(out.join("intermediate.key"), inter_key.serialize_pem())?;

    fs::write(out.join("leaf.pem"), leaf_cert.pem())?;
    fs::write(out.join("leaf.der"), leaf_cert.der().as_ref())?;
    fs::write(out.join("leaf.key"), leaf_key.serialize_pem())?;

    // Chuỗi fullchain chuẩn TLS: Leaf + Intermediate (Client giữ Root làm Trust Anchor)
    let fullchain = format!("{}{}", leaf_cert.pem(), inter_cert.pem());
    fs::write(out.join("fullchain.pem"), fullchain)?;

    println!("[INIT-PKI OK] Da tao xong he thong CA 3 tang tai ./{PKI_DIR}/:");
    println!("  1) Root CA         : root.pem / root.der / root.key");
    println!("  2) Intermediate CA : intermediate.pem / intermediate.der / intermediate.key");
    println!("  3) Leaf Cert       : leaf.pem / leaf.der / leaf.key (domain='{leaf_domain}')");
    println!("  4) TLS Fullchain   : fullchain.pem");
    Ok(())
}

// =========================================================================
// 2. INSPECT: Đọc chứng chỉ X.509 (tự nhận diện PEM hoặc DER) và in báo cáo
// =========================================================================
fn load_cert_der(path: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let raw = fs::read(path)?;
    if raw.starts_with(b"-----BEGIN") {
        let (_, pem) =
            parse_x509_pem(&raw).map_err(|e| format!("Loi giai ma PEM '{path}': {e:?}"))?;
        Ok(pem.contents)
    } else {
        Ok(raw)
    }
}

fn cmd_inspect(path: &str) -> Result<(), Box<dyn Error>> {
    let der = load_cert_der(path)?;
    let (_, cert) = X509Certificate::from_der(&der)
        .map_err(|e| format!("Loi giai ma X.509 DER '{path}': {e:?}"))?;

    println!("================ X.509 CERTIFICATE AUDIT ================");
    println!("File        : {path} ({} B DER)", der.len());
    println!("Version     : v{}", cert.version().0 + 1);
    println!("Serial      : {}", cert.raw_serial_as_string());
    println!("Subject     : {}", cert.subject());
    println!("Issuer      : {}", cert.issuer());
    println!("Sig Alg OID : {}", cert.signature_algorithm.algorithm);
    println!(
        "Validity    : {} -> {} (Hien tai hop le: {})",
        cert.validity().not_before,
        cert.validity().not_after,
        cert.validity().is_valid()
    );
    println!("Is CA       : {}", cert.is_ca());

    // Kiểm tra BasicConstraints (path_len_constraint)
    if let Ok(Some(bc)) = cert.basic_constraints() {
        println!(
            "Constraints : ca={}, path_len={:?}",
            bc.value.ca, bc.value.path_len_constraint
        );
    }

    // Kiểm tra KeyUsage
    if let Ok(Some(ku)) = cert.key_usage() {
        let mut flags = Vec::new();
        if ku.value.digital_signature() {
            flags.push("DigitalSignature");
        }
        if ku.value.key_encipherment() {
            flags.push("KeyEncipherment");
        }
        if ku.value.key_cert_sign() {
            flags.push("KeyCertSign");
        }
        if ku.value.crl_sign() {
            flags.push("CRLSign");
        }
        println!("Key Usage   : {:?}", flags);
    }

    // Kiểm tra Subject Alternative Names (SAN)
    if let Ok(Some(san)) = cert.subject_alternative_name() {
        let names: Vec<String> = san
            .value
            .general_names
            .iter()
            .map(|n| format!("{n:?}"))
            .collect();
        println!("SANs        : {}", names.join(", "));
    } else {
        println!("SANs        : (Khong co)");
    }
    println!("=========================================================");
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");

    match cmd {
        "init-pki" => {
            let domain = args.get(1).map(String::as_str).unwrap_or("api.lab.local");
            cmd_init_pki(domain)?;
        }
        "inspect" => {
            let path = args
                .get(1)
                .ok_or("Cach dung: cargo run -- inspect <path_to_cert.pem_hoac_der>")?;
            cmd_inspect(path)?;
        }
        _ => {
            println!("mini-ca-pki - He thong CA noi bo 3 tang & Kiem toan X.509");
            println!("Cach dung:");
            println!("  1) Tao PKI 3 tang : cargo run -- init-pki [domain_mac_dinh_api.lab.local]");
            println!("  2) Kiem toan cert : cargo run -- inspect <cert.pem_hoac_cert.der>");
        }
    }
    Ok(())
}

// 4. Chạy và kiểm tra trên PowerShell
// # 1. Tạo trọn bộ CA 3 tầng (Root -> Intermediate -> Leaf)
// cargo run -- init-pki api.lab.local

// # 2. Kiểm toán chứng chỉ ở cả 2 định dạng PEM và DER
// cargo run -- inspect pki_out/root.pem
// cargo run -- inspect pki_out/intermediate.pem
// cargo run -- inspect pki_out/leaf.der
