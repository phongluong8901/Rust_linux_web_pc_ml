use serde::Serialize;
use std::collections::HashSet;
use std::env;
use std::error::Error;
use std::fs;
use std::path::Path;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, ExprCall, ExprMethodCall, ExprUnsafe, ItemFn, Lit, Path as SynPath};
use walkdir::{DirEntry, WalkDir};

const IGNORED_DIRS: &[&str] = &[".git", "target", "node_modules"];

#[derive(Debug, Serialize)]
struct SastFinding {
    file: String,
    line: usize,
    severity: &'static str,
    rule_id: &'static str,
    message: String,
}

// =========================================================================
// 1. AST VISITOR: Duyệt từng nút cú pháp trong 1 tệp .rs
// =========================================================================
struct SecurityVisitor {
    file: String,
    in_async_fn: bool,
    findings: Vec<SastFinding>,
    // Tránh ghi trùng cùng 1 luật trên cùng 1 dòng
    seen: HashSet<(usize, &'static str)>,
}

impl SecurityVisitor {
    fn new(file: String) -> Self {
        Self {
            file,
            in_async_fn: false,
            findings: Vec::new(),
            seen: HashSet::new(),
        }
    }

    fn report(&mut self, line: usize, severity: &'static str, rule_id: &'static str, msg: String) {
        if self.seen.insert((line, rule_id)) {
            self.findings.push(SastFinding {
                file: self.file.clone(),
                line,
                severity,
                rule_id,
                message: msg,
            });
        }
    }
}

impl<'ast> Visit<'ast> for SecurityVisitor {
    // 1. Kiểm tra `unsafe fn` và đánh dấu ngữ cảnh đang ở trong `async fn`
    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        if node.sig.unsafety.is_some() {
            self.report(
                node.sig.span().start().line,
                "MEDIUM",
                "SAST-UNSAFE-01",
                format!("Khai bao ham unsafe fn '{}'", node.sig.ident),
            );
        }

        let prev_async = self.in_async_fn;
        self.in_async_fn = node.sig.asyncness.is_some();
        visit::visit_item_fn(self, node);
        self.in_async_fn = prev_async;
    }

    // 2. Thống kê các khối `unsafe { ... }`
    fn visit_expr_unsafe(&mut self, node: &'ast ExprUnsafe) {
        self.report(
            node.unsafe_token.span.start().line,
            "MEDIUM",
            "SAST-UNSAFE-01",
            "Phat hien khoi ma `unsafe { ... }` -> can review an toan bo nho.".to_string(),
        );
        visit::visit_expr_unsafe(self, node);
    }

    // 3. Phát hiện `.unwrap()` / `.expect()` (nâng mức HIGH nếu nằm trong async fn)
    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        let method = node.method.to_string();
        if method == "unwrap" || method == "expect" {
            let line = node.method.span().start().line;
            if self.in_async_fn {
                self.report(
                    line,
                    "HIGH",
                    "SAST-PANIC-01",
                    format!(
                        "Goi `.{method}()` ben trong `async fn` -> co the lam panic/crash worker xu ly request!"
                    ),
                );
            } else {
                self.report(
                    line,
                    "LOW",
                    "SAST-PANIC-01",
                    format!("Goi `.{method}()` -> nen xu ly loi bang `?` hoac `match`."),
                );
            }
        }
        visit::visit_expr_method_call(self, node);
    }

    // 4. Phát hiện `Command::new(...)` truyền tham số động hoặc gọi trực tiếp shell
    fn visit_expr_call(&mut self, node: &'ast ExprCall) {
        if let Expr::Path(expr_path) = &*node.func {
            let segs: Vec<String> = expr_path
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();

            let is_cmd_new = segs.len() >= 2
                && segs[segs.len() - 2] == "Command"
                && segs[segs.len() - 1] == "new";

            if is_cmd_new {
                let line = node.span().start().line;
                match node.args.first() {
                    Some(Expr::Lit(expr_lit)) => {
                        if let Lit::Str(lit_str) = &expr_lit.lit {
                            let bin = lit_str.value().to_ascii_lowercase();
                            if matches!(
                                bin.as_str(),
                                "sh" | "bash" | "cmd" | "cmd.exe" | "powershell" | "pwsh"
                            ) {
                                self.report(
                                    line,
                                    "MEDIUM",
                                    "SAST-CMDI-02",
                                    format!(
                                        "`Command::new(\"{}\")` goi truc tiep shell -> rui ro Command Injection neu ghep tham so.",
                                        lit_str.value()
                                    ),
                                );
                            }
                        }
                    }
                    Some(_) => {
                        self.report(
                            line,
                            "HIGH",
                            "SAST-CMDI-01",
                            "`Command::new(...)` nhan tham so dong (khong phai chuoi tinh) -> nguy co Command Injection!"
                                .to_string(),
                        );
                    }
                    None => {}
                }
            }
        }
        visit::visit_expr_call(self, node);
    }

    // 5. Phát hiện sử dụng hàm băm yếu (MD5 / SHA-1) qua đường dẫn AST
    fn visit_path(&mut self, node: &'ast SynPath) {
        for seg in &node.segments {
            let ident = seg.ident.to_string();
            let lower = ident.to_ascii_lowercase();
            if matches!(lower.as_str(), "md5" | "sha1" | "sha1_smol") {
                self.report(
                    seg.ident.span().start().line,
                    "HIGH",
                    "SAST-CRYPTO-01",
                    format!(
                        "Phat hien tham chieu ham bam yeu `{ident}` -> nen thay bang SHA-256 hoac BLAKE3."
                    ),
                );
            }
        }
        visit::visit_path(self, node);
    }
}

fn is_ignored_dir(entry: &DirEntry) -> bool {
    if !entry.file_type().is_dir() {
        return false;
    }
    entry
        .file_name()
        .to_str()
        .map(|n| IGNORED_DIRS.contains(&n))
        .unwrap_or(false)
}

fn lint_file(path: &Path) -> Vec<SastFinding> {
    let Ok(code) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(ast) = syn::parse_file(&code) else {
        eprintln!("[WARN] Khong parse duoc AST tep '{}'", path.display());
        return Vec::new();
    };

    let mut visitor = SecurityVisitor::new(path.to_string_lossy().replace('\\', "/"));
    visitor.visit_file(&ast);
    visitor.findings
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let target = args.first().map(String::as_str).unwrap_or(".");

    let mut files_scanned = 0usize;
    let mut all_findings = Vec::new();

    for entry in WalkDir::new(target)
        .into_iter()
        .filter_entry(|e| !is_ignored_dir(e))
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("rs") {
            files_scanned += 1;
            all_findings.extend(lint_file(path));
        }
    }

    all_findings.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));

    println!("[RUST-AST-LINTER] Da quet {files_scanned} tep .rs tai '{target}'\n");
    if all_findings.is_empty() {
        println!("[PASS] Khong phat hien mau code rui ro nao.");
    } else {
        let mut high = 0;
        let mut medium = 0;
        let mut low = 0;

        for f in &all_findings {
            match f.severity {
                "HIGH" => high += 1,
                "MEDIUM" => medium += 1,
                _ => low += 1,
            }
            println!(
                "  [{}][{}] {}:{} | {}",
                f.severity, f.rule_id, f.file, f.line, f.message
            );
        }
        println!(
            "\n[TONG KET] {} phat hien (HIGH={high}, MEDIUM={medium}, LOW={low}).",
            all_findings.len()
        );
    }

    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// # 1. Tạo 1 tệp Rust mẫu chứa đủ 4 loại lỗi để kiểm chứng AST Linter
// New-Item -ItemType Directory -Force .\sample_rs | Out-Null
// @"
// use std::process::Command;

// async fn handle_request(user_cmd: &str) {
//     let port: u16 = "8080".parse().unwrap();
//     let _ = Command::new(user_cmd).status();
//     let _ = Command::new("powershell").arg("-c").arg("whoami").status();
//     let _digest = md5::compute(b"hello");
//     unsafe {
//         let _x = port;
//     }
// }
// "@ | Set-Content -Encoding utf8 .\sample_rs\vuln_demo.rs

// # 2. Chạy quét AST trên tệp mẫu
// cargo run -- .\sample_rs

// # 3. Thử quét ngược lại chính các project Rust bạn đã viết ở Nhóm 3 / Nhóm 4!
// cargo run -- ..
