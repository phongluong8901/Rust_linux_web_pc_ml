Sang Project 3 (project cuối cùng của Nhóm 6 — SAST & Supply Chain): cargo-sbom-auditor (toml + serde + semver + sha2) — công cụ kiểm toán chuỗi cung ứng cho dự án Rust:

Đọc Cargo.lock: Trích xuất toàn bộ cây phụ thuộc (tên crate, phiên bản, nguồn registry, checksum).
Sinh SBOM chuẩn CycloneDX 1.5 JSON (sbom.cdx.json): Gắn định danh chuẩn purl (pkg:cargo/<name>@<version>) và băm SHA-256 toàn vẹn của Cargo.lock.
Phát hiện trùng lặp phiên bản (Duplicate Crates): Cảnh báo khi dự án kéo vào nhiều phiên bản khác nhau của cùng một crate (gây phình binary và dễ sót bản vá bảo mật).

Lộ trình 2 bước cho cargo-sbom-auditor:

Bước 1: Parse Cargo.lock, sinh tệp CycloneDX SBOM JSON (sbom.cdx.json) và thống kê các crate bị trùng phiên bản.
Bước 2: Bổ sung đối chiếu lỗ hổng offline bằng semver::VersionReq với tệp advisories.json (kèm chế độ tạo file advisory mẫu) và trả về exit code = 1 nếu phát hiện crate dính CVE.