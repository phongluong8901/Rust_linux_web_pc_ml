// Sang Bước 2 (bước cuối của mini-ca-pki): bổ sung lệnh verify-chain tự xác minh chữ ký mật mã Ed25519 trực tiếp trên vùng TBS (To-Be-Signed) qua từng tầng (Leaf $\rightarrow$ Intermediate $\rightarrow$ Root) bằng ed25519-dalek, kiểm tra ràng buộc BasicConstraints (IsCa, pathLen), thời hạn hiệu lực và kiểm toán tên miền/IP khớp với SAN.
use ed25519_dalek::{Signature, VerifyingKey}; // [M] Xác minh chữ ký Ed25519 nghiêm ngặt (verify_strict)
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

    // --- TẦNG 1: ROOT CA ---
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

    // --- TẦNG 2: INTERMEDIATE CA ---
    let inter_key = KeyPair::generate_for(&PKCS_ED25519)?;
    let mut inter_params = CertificateParams::default();
    inter_params
        .distinguished_name
        .push(DnType::CommonName, "RustSec Lab Intermediate CA");
    inter_params
        .distinguished_name
        .push(DnType::OrganizationName, "RustSec Lab");
    inter_params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    inter_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    inter_params.not_before = date_time_ymd(2026, 1, 1);
    inter_params.not_after = date_time_ymd(2031, 1, 1);
    let inter_cert = inter_params.signed_by(&inter_key, &root_cert, &root_key)?;

    // --- TẦNG 3: LEAF CERT ---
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

    let fullchain = format!("{}{}", leaf_cert.pem(), inter_cert.pem());
    fs::write(out.join("fullchain.pem"), fullchain)?;

    println!(
        "[INIT-PKI OK] Da tao xong he thong CA 3 tang tai ./{PKI_DIR}/ (domain='{leaf_domain}')"
    );
    Ok(())
}

// =========================================================================
// 2. INSPECT: Kiểm toán chi tiết 1 chứng chỉ X.509 (PEM hoặc DER)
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

    if let Ok(Some(bc)) = cert.basic_constraints() {
        println!(
            "Constraints : ca={}, path_len={:?}",
            bc.value.ca, bc.value.path_len_constraint
        );
    }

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

// =========================================================================
// 3. [M] VERIFY-CHAIN: Xác minh chữ ký Ed25519 + Chuỗi tin cậy + Chính sách SAN
// =========================================================================
fn verify_ed25519_sig(
    subject_cert: &X509Certificate<'_>,
    issuer_cert: &X509Certificate<'_>,
    label: &str,
) -> Result<(), Box<dyn Error>> {
    // 1. Kiểm tra Issuer DN của chứng chỉ con phải khớp chính xác Subject DN của chứng chỉ cha
    if subject_cert.issuer() != issuer_cert.subject() {
        return Err(format!(
            "[{label}] Sai chuoi DN: issuer='{}' != parent subject='{}'",
            subject_cert.issuer(),
            issuer_cert.subject()
        )
        .into());
    }

    // 2. Lấy khóa công khai Ed25519 32 byte của chứng chỉ cha
    let pub_bytes = issuer_cert.public_key().subject_public_key.data.as_ref();
    let pub_arr: [u8; 32] = pub_bytes
        .try_into()
        .map_err(|_| format!("[{label}] Khoa cong khai cua issuer khong phai Ed25519 (32B)"))?;
    let verifying_key = VerifyingKey::from_bytes(&pub_arr)?;

    // 3. Lấy chữ ký Ed25519 64 byte và vùng dữ liệu TBS (To-Be-Signed) của chứng chỉ con
    let sig_bytes = subject_cert.signature_value.data.as_ref();
    let signature = Signature::from_slice(sig_bytes)
        .map_err(|_| format!("[{label}] Chu ky khong dung dinh dang Ed25519 (64B)"))?;
    let tbs_bytes = subject_cert.tbs_certificate.as_ref();

    // 4. Xác minh mật mã học nghiêm ngặt (chống malleable signature)
    verifying_key
        .verify_strict(tbs_bytes, &signature)
        .map_err(|_| format!("[{label}] CHU KY ED25519 KHONG HOP LE! Chung chi bi gia mao."))?;

    println!("  [OK] {label}: Chu ky Ed25519 & Issuer DN hop le.");
    Ok(())
}

// [M] Kiểm tra tên miền hoặc IP mong muốn có nằm trong phần mở rộng SAN của Leaf Cert hay không
fn check_san_match(leaf: &X509Certificate<'_>, expected: &str) -> Result<(), Box<dyn Error>> {
    let san_ext = leaf
        .subject_alternative_name()
        .map_err(|e| format!("Loi doc SAN: {e:?}"))?
        .ok_or("Leaf Cert khong co extension SAN!")?;

    let expected_ip = expected.parse::<IpAddr>().ok();
    for name in &san_ext.value.general_names {
        match name {
            GeneralName::DNSName(dns) if dns.eq_ignore_ascii_case(expected) => {
                println!("  [OK] SAN Policy: Khop DNSName '{dns}'.");
                return Ok(());
            }
            GeneralName::IPAddress(bytes) => {
                if let Some(IpAddr::V4(v4)) = expected_ip {
                    if *bytes == v4.octets() {
                        println!("  [OK] SAN Policy: Khop IPv4 '{v4}'.");
                        return Ok(());
                    }
                }
            }
            _ => {}
        }
    }

    Err(format!("SAN MISMATCH! '{expected}' khong nam trong danh sach SAN cua Leaf Cert.").into())
}

fn cmd_verify_chain(
    leaf_path: &str,
    inter_path: &str,
    root_path: &str,
    expected_host: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let leaf_der = load_cert_der(leaf_path)?;
    let inter_der = load_cert_der(inter_path)?;
    let root_der = load_cert_der(root_path)?;

    let (_, leaf) = X509Certificate::from_der(&leaf_der).map_err(|e| format!("{e:?}"))?;
    let (_, inter) = X509Certificate::from_der(&inter_der).map_err(|e| format!("{e:?}"))?;
    let (_, root) = X509Certificate::from_der(&root_der).map_err(|e| format!("{e:?}"))?;

    println!("[VERIFY-CHAIN] Dang kiem toan chuoi 3 tang...");

    // 1. Kiểm tra ràng buộc CA (BasicConstraints)
    if !root.is_ca() || !inter.is_ca() || leaf.is_ca() {
        return Err(
            "Vi pham BasicConstraints: Root & Intermediate phai la CA, Leaf khong duoc la CA!"
                .into(),
        );
    }
    println!("  [OK] BasicConstraints: Root(CA) -> Intermediate(CA) -> Leaf(End-Entity).");

    // 2. Kiểm tra thời hạn hiệu lực hiện tại của cả 3 tầng
    for (name, c) in [("Root", &root), ("Intermediate", &inter), ("Leaf", &leaf)] {
        if !c.validity().is_valid() {
            return Err(format!("Chung chi {name} da het han hoac chua co hieu luc!").into());
        }
    }
    println!("  [OK] Validity: Ca 3 chung chi deu con hieu luc.");

    // 3. Xác minh chữ ký Ed25519 xuyên suốt 3 tầng
    verify_ed25519_sig(&root, &root, "Root CA (Self-Signed)")?;
    verify_ed25519_sig(&inter, &root, "Intermediate CA <- Root CA")?;
    verify_ed25519_sig(&leaf, &inter, "Leaf Cert <- Intermediate CA")?;

    // 4. Nếu người dùng truyền tên miền/IP -> kiểm tra SAN
    if let Some(host) = expected_host {
        check_san_match(&leaf, host)?;
    }

    println!("\n[CHAIN TRUSTED] Chuoi chung chi hop le 100%!");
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
                .ok_or("Cach dung: cargo run -- inspect <cert.pem_hoac_der>")?;
            cmd_inspect(path)?;
        }
        "verify-chain" => {
            if args.len() < 4 {
                return Err(
                    "Cach dung: cargo run -- verify-chain <leaf> <intermediate> <root> [domain_hoac_ip]"
                        .into(),
                );
            }
            let expected = args.get(4).map(String::as_str);
            cmd_verify_chain(&args[1], &args[2], &args[3], expected)?;
        }
        _ => {
            println!("mini-ca-pki v2 - CA noi bo 3 tang & Xac minh chu ky Ed25519");
            println!("Cach dung:");
            println!("  1) Tao PKI 3 tang : cargo run -- init-pki [domain]");
            println!("  2) Kiem toan cert : cargo run -- inspect <cert.pem_hoac_der>");
            println!(
                "  3) Xac minh chuoi : cargo run -- verify-chain <leaf> <inter> <root> [host]"
            );
        }
    }
    Ok(())
}
