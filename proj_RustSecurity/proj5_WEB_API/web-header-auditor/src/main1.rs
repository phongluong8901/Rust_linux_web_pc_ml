use reqwest::header::HeaderMap;
use serde::Serialize;
use std::env;
use std::error::Error;
use std::time::Duration;
use url::Url;

#[derive(Debug, Serialize)]
struct Finding {
    severity: &'static str,
    code: &'static str,
    message: String,
    remediation: &'static str,
}

fn get_hdr<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

// =========================================================================
// 1. KIỂM TOÁN SECURITY HEADERS, COOKIE FLAGS, CORS & BANNER DISCLOSURE
// =========================================================================
fn audit_headers(final_url: &Url, headers: &HeaderMap) -> Vec<Finding> {
    let mut findings = Vec::new();
    let is_https = final_url.scheme() == "https";

    // 1. HSTS (chỉ có ý nghĩa trên HTTPS)
    if is_https {
        match get_hdr(headers, "strict-transport-security") {
            None => findings.push(Finding {
                severity: "HIGH",
                code: "HDR-HSTS-001",
                message: "Thieu header 'Strict-Transport-Security' (HSTS).".into(),
                remediation: "Them: Strict-Transport-Security: max-age=31536000; includeSubDomains",
            }),
            Some(val) if !val.to_ascii_lowercase().contains("max-age=") => findings.push(Finding {
                severity: "MEDIUM",
                code: "HDR-HSTS-002",
                message: format!("Header HSTS khong hop le (thieu max-age): '{val}'"),
                remediation: "Dat max-age toi thieu 31536000 (1 nam).",
            }),
            _ => {}
        }
    } else {
        findings.push(Finding {
            severity: "HIGH",
            code: "HDR-TLS-001",
            message: "Trang dich phuc vu qua HTTP khong ma hoa (khong redirect sang HTTPS).".into(),
            remediation: "Bat HTTPS va chuyen huong 301/308 toan bo HTTP sang HTTPS.",
        });
    }

    // 2. Content-Security-Policy (CSP)
    match get_hdr(headers, "content-security-policy") {
        None => findings.push(Finding {
            severity: "HIGH",
            code: "HDR-CSP-001",
            message: "Thieu header 'Content-Security-Policy' (CSP).".into(),
            remediation: "Cau hinh CSP chat che (vd: default-src 'self'; object-src 'none').",
        }),
        Some(csp) => {
            let lower = csp.to_ascii_lowercase();
            if lower.contains("'unsafe-inline'") || lower.contains("'unsafe-eval'") {
                findings.push(Finding {
                    severity: "MEDIUM",
                    code: "HDR-CSP-002",
                    message: "CSP chua 'unsafe-inline' hoac 'unsafe-eval' -> giam hieu luc chong XSS."
                        .into(),
                    remediation: "Dung nonce hoac hash thay cho 'unsafe-inline' va loai bo 'unsafe-eval'.",
                });
            }
        }
    }

    // 3. X-Content-Type-Options
    match get_hdr(headers, "x-content-type-options") {
        Some(v) if v.eq_ignore_ascii_case("nosniff") => {}
        _ => findings.push(Finding {
            severity: "MEDIUM",
            code: "HDR-XCTO-001",
            message: "Thieu hoac sai 'X-Content-Type-Options: nosniff'.".into(),
            remediation: "Them: X-Content-Type-Options: nosniff de chong MIME-sniffing.",
        }),
    }

    // 4. Clickjacking protection (X-Frame-Options hoặc CSP frame-ancestors)
    let has_frame_ancestors = get_hdr(headers, "content-security-policy")
        .map(|v| v.to_ascii_lowercase().contains("frame-ancestors"))
        .unwrap_or(false);
    if get_hdr(headers, "x-frame-options").is_none() && !has_frame_ancestors {
        findings.push(Finding {
            severity: "MEDIUM",
            code: "HDR-CLICK-001",
            message: "Thieu bao ve Clickjacking ('X-Frame-Options' hoac CSP 'frame-ancestors')."
                .into(),
            remediation: "Them X-Frame-Options: DENY (hoac SAMEORIGIN) va CSP frame-ancestors 'none'.",
        });
    }

    // 5. Referrer-Policy
    if get_hdr(headers, "referrer-policy").is_none() {
        findings.push(Finding {
            severity: "LOW",
            code: "HDR-REF-001",
            message: "Thieu header 'Referrer-Policy'.".into(),
            remediation: "Them: Referrer-Policy: strict-origin-when-cross-origin",
        });
    }

    // 6. Kiểm tra cấu hình CORS quá mở
    if let Some(acao) = get_hdr(headers, "access-control-allow-origin") {
        let acac = get_hdr(headers, "access-control-allow-credentials")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        if acao.trim() == "*" && acac {
            findings.push(Finding {
                severity: "CRITICAL",
                code: "HDR-CORS-001",
                message: "CORS nguy hiem: Access-Control-Allow-Origin='*' kem Allow-Credentials=true!"
                    .into(),
                remediation: "Khong dung wildcard '*' khi bat credentials; chi allowlist origin cu the.",
            });
        } else if acao.trim() == "*" {
            findings.push(Finding {
                severity: "LOW",
                code: "HDR-CORS-002",
                message: "CORS mo rong: Access-Control-Allow-Origin: *.".into(),
                remediation: "Kiem tra lai neu API chua du lieu noi bo/rieng tu thi chi allowlist domain tin cay.",
            });
        }
    }

    // 7. Lộ thông tin phiên bản phần mềm (Information Disclosure)
    for (hdr_name, code) in [
        ("server", "HDR-INFO-001"),
        ("x-powered-by", "HDR-INFO-002"),
        ("x-aspnet-version", "HDR-INFO-003"),
    ] {
        if let Some(val) = get_hdr(headers, hdr_name) {
            findings.push(Finding {
                severity: "LOW",
                code,
                message: format!("Lo banner phan mem qua header '{hdr_name}': '{val}'"),
                remediation: "An hoac xoa phien ban chi tiet trong cau hinh reverse proxy / framework.",
            });
        }
    }

    // 8. Kiểm tra cờ bảo mật trên từng header Set-Cookie
    for cookie_val in headers.get_all("set-cookie") {
        let Ok(raw) = cookie_val.to_str() else {
            continue;
        };
        let cookie_name = raw.split('=').next().unwrap_or("unknown").trim();
        let lower = raw.to_ascii_lowercase();

        if !lower.contains("httponly") {
            findings.push(Finding {
                severity: "MEDIUM",
                code: "CK-HTTPONLY",
                message: format!("Cookie '{cookie_name}' thieu co 'HttpOnly'."),
                remediation: "Them co HttpOnly de ngan JavaScript doc cookie neu xay ra XSS.",
            });
        }
        if is_https && !lower.contains("secure") {
            findings.push(Finding {
                severity: "MEDIUM",
                code: "CK-SECURE",
                message: format!("Cookie '{cookie_name}' thieu co 'Secure' tren trang HTTPS."),
                remediation: "Them co Secure de trinh duyet chi gui cookie qua ket noi HTTPS.",
            });
        }
        if !lower.contains("samesite=") {
            findings.push(Finding {
                severity: "LOW",
                code: "CK-SAMESITE",
                message: format!("Cookie '{cookie_name}' thieu thuoc tinh 'SameSite'."),
                remediation: "Dat SameSite=Lax hoac SameSite=Strict de giam rui ro CSRF.",
            });
        }
    }

    findings
}

// Tính điểm bảo mật (0..100) và xếp hạng (A..F)
fn score_and_grade(findings: &[Finding]) -> (u8, &'static str) {
    let mut score: i32 = 100;
    for f in findings {
        score -= match f.severity {
            "CRITICAL" => 30,
            "HIGH" => 15,
            "MEDIUM" => 8,
            "LOW" => 3,
            _ => 0,
        };
    }
    let clamped = score.clamp(0, 100) as u8;
    let grade = match clamped {
        90..=100 => "A",
        80..=89 => "B",
        70..=79 => "C",
        55..=69 => "D",
        _ => "F",
    };
    (clamped, grade)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(raw_url) = args.first() else {
        println!("web-header-auditor - Kiem toan HTTP Security Headers, Cookie & CORS");
        println!("Cach dung: cargo run -- <url>");
        println!("Vi du    : cargo run -- https://example.com");
        return Ok(());
    };

    let target = Url::parse(raw_url)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("RustSec-Header-Auditor/0.1")
        .build()?;

    let resp = client.get(target.clone()).send().await?;
    let status = resp.status();
    let final_url = resp.url().clone();
    let headers = resp.headers().clone();

    let findings = audit_headers(&final_url, &headers);
    let (score, grade) = score_and_grade(&findings);

    println!("================ WEB HEADER AUDIT ================");
    println!("Target URL : {target}");
    println!("Final URL  : {final_url}");
    println!("HTTP Status: {status}");
    println!("Score/Grade: {score}/100 (Grade {grade})");
    println!("--------------------------------------------------");
    if findings.is_empty() {
        println!("[PASS] Tat ca cac chinh sach HTTP Header co ban deu dat chuan!");
    } else {
        for f in &findings {
            println!("  [{}][{}] {}", f.severity, f.code, f.message);
            println!("     -> Fix: {}", f.remediation);
        }
        println!("\n[TONG KET] Phat hien {} van de.", findings.len());
    }
    println!("==================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// # 1. Quét thử một trang web công khai
// cargo run -- https://example.com

// # 2. Quét thử một trang có đầy đủ header bảo mật hơn để so sánh điểm
// cargo run -- https://github.com
