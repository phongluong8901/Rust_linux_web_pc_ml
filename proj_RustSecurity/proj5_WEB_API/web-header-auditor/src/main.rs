// Sang Bước 2 (bước cuối của web-header-auditor): bổ sung phân tích HTML thụ động bằng scraper và xuất báo cáo định dạng JSON (--json) / Markdown (--md):

// HTML Passive Audit (scraper):
// Kiểm tra <meta http-equiv="Content-Security-Policy"> (nếu header HTTP thiếu CSP nhưng trang có cấu hình meta CSP thì ghi nhận).
// Cảnh báo các thẻ <script src="https://..."> nạp từ nguồn bên ngoài nhưng thiếu Subresource Integrity (integrity).
// Cảnh báo <form action="http://..."> gửi dữ liệu qua HTTP không mã hóa trên trang HTTPS.
// Cảnh báo liên kết ngoài <a target="_blank"> thiếu rel="noopener".
// Xuất báo cáo: Hỗ trợ in trực tiếp dạng Console, JSON (--json) hoặc Markdown (--md) để lưu vào tài liệu kiểm toán.

use reqwest::header::HeaderMap;
use scraper::{Html, Selector}; // [M] Phân tích DOM HTML thụ động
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

#[derive(Debug, Serialize)]
struct WebAuditReport {
    target_url: String,
    final_url: String,
    http_status: u16,
    score: u8,
    grade: &'static str,
    findings: Vec<Finding>,
}

fn get_hdr<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

// =========================================================================
// 1. KIỂM TOÁN HTTP HEADERS, COOKIE FLAGS, CORS & BANNER DISCLOSURE
// =========================================================================
fn audit_headers(final_url: &Url, headers: &HeaderMap) -> Vec<Finding> {
    let mut findings = Vec::new();
    let is_https = final_url.scheme() == "https";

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
                    remediation: "Dung nonce/hash thay cho 'unsafe-inline' va loai bo 'unsafe-eval'.",
                });
            }
        }
    }

    match get_hdr(headers, "x-content-type-options") {
        Some(v) if v.eq_ignore_ascii_case("nosniff") => {}
        _ => findings.push(Finding {
            severity: "MEDIUM",
            code: "HDR-XCTO-001",
            message: "Thieu hoac sai 'X-Content-Type-Options: nosniff'.".into(),
            remediation: "Them: X-Content-Type-Options: nosniff de chong MIME-sniffing.",
        }),
    }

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

    if get_hdr(headers, "referrer-policy").is_none() {
        findings.push(Finding {
            severity: "LOW",
            code: "HDR-REF-001",
            message: "Thieu header 'Referrer-Policy'.".into(),
            remediation: "Them: Referrer-Policy: strict-origin-when-cross-origin",
        });
    }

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

// =========================================================================
// 2. [M] PHÂN TÍCH HTML THỤ ĐỘNG BẰNG SCRAPER (META CSP, SRI, FORM, TABNABBING)
// =========================================================================
fn audit_html(final_url: &Url, body: &str, findings: &mut Vec<Finding>) {
    let doc = Html::parse_document(body);
    let page_host = final_url.host_str().unwrap_or("");
    let is_https = final_url.scheme() == "https";

    // 1. Kiểm tra <meta http-equiv="Content-Security-Policy">
    if let Ok(sel) = Selector::parse("meta[http-equiv]") {
        for el in doc.select(&sel) {
            if let Some(eq) = el.value().attr("http-equiv") {
                if eq.eq_ignore_ascii_case("content-security-policy") {
                    findings.push(Finding {
                        severity: "INFO",
                        code: "HTML-CSP-META",
                        message: "Trang khai bao CSP qua the <meta> (khuyen nghi dung HTTP header de ho tro frame-ancestors)."
                            .into(),
                        remediation: "Chuyen chinh sach CSP sang HTTP Response Header.",
                    });
                    break;
                }
            }
        }
    }

    // 2. Kiểm tra <script src="..."> bên ngoài thiếu Subresource Integrity (SRI)
    if let Ok(sel) = Selector::parse("script[src]") {
        let mut missing_sri = 0usize;
        for el in doc.select(&sel) {
            let Some(src) = el.value().attr("src") else {
                continue;
            };
            if let Ok(resolved) = final_url.join(src) {
                let is_external = resolved.host_str().unwrap_or("") != page_host;
                if is_external && el.value().attr("integrity").is_none() {
                    missing_sri += 1;
                }
            }
        }
        if missing_sri > 0 {
            findings.push(Finding {
                severity: "LOW",
                code: "HTML-SRI-001",
                message: format!(
                    "Co {missing_sri} the <script> nap tu domain ben ngoai thieu thuoc tinh SRI ('integrity')."
                ),
                remediation: "Them integrity=\"sha384-...\" va crossorigin=\"anonymous\" cho script tu CDN ben ngoai.",
            });
        }
    }

    // 3. Kiểm tra <form action="http://..."> gửi dữ liệu không mã hóa trên trang HTTPS
    if is_https {
        if let Ok(sel) = Selector::parse("form[action]") {
            for el in doc.select(&sel) {
                if let Some(action) = el.value().attr("action") {
                    if action.trim().to_ascii_lowercase().starts_with("http://") {
                        findings.push(Finding {
                            severity: "HIGH",
                            code: "HTML-FORM-001",
                            message: format!(
                                "Phat hien <form> gui du lieu qua HTTP khong ma hoa: action='{action}'."
                            ),
                            remediation: "Doi action cua form sang HTTPS hoac duong dan tuong doi.",
                        });
                    }
                }
            }
        }
    }

    // 4. Kiểm tra <a target="_blank"> thiếu rel="noopener"
    if let Ok(sel) = Selector::parse("a[target=\"_blank\"]") {
        let mut unsafe_links = 0usize;
        for el in doc.select(&sel) {
            let rel = el.value().attr("rel").unwrap_or("").to_ascii_lowercase();
            if !rel.contains("noopener") {
                unsafe_links += 1;
            }
        }
        if unsafe_links > 0 {
            findings.push(Finding {
                severity: "LOW",
                code: "HTML-LINK-001",
                message: format!(
                    "Co {unsafe_links} lien ket target=\"_blank\" thieu rel=\"noopener\"."
                ),
                remediation: "Them rel=\"noopener noreferrer\" vao cac lien ket mo tab moi.",
            });
        }
    }
}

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

// =========================================================================
// 3. [M] XUẤT BÁO CÁO MARKDOWN (--md)
// =========================================================================
fn render_markdown(r: &WebAuditReport) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Web Security Header Audit: `{}`\n\n", r.final_url));
    out.push_str(&format!("- **Target URL:** {}\n", r.target_url));
    out.push_str(&format!("- **HTTP Status:** {}\n", r.http_status));
    out.push_str(&format!(
        "- **Security Score:** **{}/100 (Grade {})**\n\n",
        r.score, r.grade
    ));

    if r.findings.is_empty() {
        out.push_str("Khong phat hien van de bao mat nao.\n");
    } else {
        out.push_str("| Severity | Code | Finding | Remediation |\n");
        out.push_str("|---|---|---|---|\n");
        for f in &r.findings {
            out.push_str(&format!(
                "| **{}** | `{}` | {} | {} |\n",
                f.severity,
                f.code,
                f.message.replace('|', "\\|"),
                f.remediation.replace('|', "\\|")
            ));
        }
    }
    out
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let json_mode = raw_args.iter().any(|a| a == "--json");
    let md_mode = raw_args.iter().any(|a| a == "--md");
    let args: Vec<String> = raw_args
        .into_iter()
        .filter(|a| a != "--json" && a != "--md")
        .collect();

    let Some(raw_url) = args.first() else {
        println!("web-header-auditor v2 - HTTP Headers + HTML Passive Audit + JSON/Markdown");
        println!("Cach dung: cargo run -- <url> [--json | --md]");
        println!("Vi du    : cargo run -- https://example.com --md");
        return Ok(());
    };

    let target = Url::parse(raw_url)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("RustSec-Header-Auditor/0.2")
        .build()?;

    let resp = client.get(target.clone()).send().await?;
    let status = resp.status();
    let final_url = resp.url().clone();
    let headers = resp.headers().clone();
    let is_html = get_hdr(&headers, "content-type")
        .map(|ct| ct.to_ascii_lowercase().contains("text/html"))
        .unwrap_or(false);
    let body = if is_html {
        resp.text().await.unwrap_or_default()
    } else {
        String::new()
    };

    let mut findings = audit_headers(&final_url, &headers);
    if is_html && !body.is_empty() {
        audit_html(&final_url, &body, &mut findings);
    }
    let (score, grade) = score_and_grade(&findings);

    let report = WebAuditReport {
        target_url: target.to_string(),
        final_url: final_url.to_string(),
        http_status: status.as_u16(),
        score,
        grade,
        findings,
    };

    if json_mode {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else if md_mode {
        println!("{}", render_markdown(&report));
    } else {
        println!("================ WEB HEADER & HTML AUDIT ================");
        println!("Target URL : {}", report.target_url);
        println!("Final URL  : {}", report.final_url);
        println!("HTTP Status: {}", report.http_status);
        println!("Score/Grade: {}/100 (Grade {})", report.score, report.grade);
        println!("---------------------------------------------------------");
        if report.findings.is_empty() {
            println!("[PASS] Tat ca cac chinh sach HTTP Header & HTML deu dat chuan!");
        } else {
            for f in &report.findings {
                println!("  [{}][{}] {}", f.severity, f.code, f.message);
                println!("     -> Fix: {}", f.remediation);
            }
            println!("\n[TONG KET] Phat hien {} van de.", report.findings.len());
        }
        println!("=========================================================");
    }

    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// # 1. Xuất báo cáo Markdown và lưu ra file audit_report.md
// cargo run -- https://example.com --md | Set-Content -Encoding utf8 audit_report.md
// Get-Content audit_report.md

// # 2. Xuất báo cáo JSON cho CI/CD
// cargo run -- https://github.com --json
