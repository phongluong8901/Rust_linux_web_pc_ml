- Nhóm 1: Mật mã học Ứng dụng & Quản lý Bí mật (Applied Crypto & Secrets)
Nắm vững cách ghép nối các primitive mật mã chuẩn công nghiệp (AEAD, KDF, ECC, xóa sạch bộ nhớ) thay vì tự chế thuật toán.
mini-age-vault (chacha20poly1305 + x25519-dalek + hkdf + zeroize + rand): Công cụ CLI mã hóa tệp/thư mục bất đối xứng theo mô hình lai (hybrid encryption) kiểu age — trao đổi khóa X25519, dẫn xuất khóa qua HKDF, mã hóa phân mảnh bằng ChaCha20-Poly1305 và tự xóa khóa khỏi RAM bằng Zeroize khi thoát.
cli-pass-manager (argon2 + aes-gcm + rusqlite + totp-rs + subtle): Két mật khẩu cục bộ dùng KDF Argon2id + AES-256-GCM, lưu vault trong SQLite, tích hợp sinh mã 2FA TOTP (RFC 6238) và so sánh khóa/hash theo thời gian hằng (ConstantTimeEq) để tránh tấn công timing.
shamir-secret-splitter (rand + sha2 + zeroize): Tự cài đặt thuật toán chia sẻ bí mật Shamir's Secret Sharing ($k$-of-$n$) trên trường hữu hạn $GF(2^8)$ để tách một master key thành $n$ mảnh, chỉ cần bất kỳ $k$ mảnh là khôi phục được nguyên vẹn.

- Nhóm 2: Hạ tầng Khóa Công Khai, mTLS & Xác thực Hiện đại (PKI & Zero-Trust Auth)
Hiểu sâu vòng đời chứng chỉ X.509, xác thực hai chiều không tin cậy mặc định và chuẩn đăng nhập chống phishing.
mini-ca-pki (rcgen + x509-parser + ed25519-dalek): Xây dựng hệ thống CA nội bộ 3 tầng (Root CA $\rightarrow$ Intermediate CA $\rightarrow$ Leaf Cert), xuất/đọc PEM và DER, kèm công cụ kiểm toán chuỗi tin cậy, ngày hết hạn và kiểm tra thuộc tính SAN/KeyUsage.
mtls-zero-trust-proxy (tokio-rustls + rustls + axum): Reverse proxy bắt buộc xác thực hai chiều (mTLS), chỉ chuyển tiếp request từ client mang chứng chỉ do CA nội bộ ký và trích xuất CN/SAN làm ngữ cảnh phân quyền cho backend.
fido2-passkey-lab (axum + webauthn-rs + tokio + serde_json): Dựng máy chủ thử nghiệm đăng ký và xác thực không mật khẩu theo chuẩn WebAuthn / Passkeys (challenge-response, chống replay bằng counter, xác minh chữ ký khóa công khai).

- Nhóm 3: An ninh Mạng Chủ động, WAF & Honeypot (Network Security & Defense)
Kiểm kê bề mặt tấn công trong lab nội bộ và xây dựng lớp phòng thủ/giám sát ngay ở tầng ứng dụng.
async-service-auditor (tokio + socket2 + rustls): Trình kiểm kê cổng TCP bất đồng bộ có giới hạn tốc độ (Semaphore + timeout) dành cho mạng lab/thiết bị tự quản, đọc banner dịch vụ và kiểm tra thông tin chứng chỉ/phiên bản TLS trả về.
mini-waf-ratelimiter (axum + tower + regex + dashmap): Reverse proxy tường lửa ứng dụng web (WAF) kiểm tra/chặn mẫu payload đáng ngờ (SQLi, XSS, Path Traversal), giới hạn tần suất kiểu Token Bucket theo IP/endpoint và ghi log JSON có cấu trúc.
low-interaction-honeypot (tokio + serde_json + chrono): Bẫy tương tác thấp giả lập dịch vụ SSH/Telnet/HTTP (chỉ mô phỏng banner và hộp thoại đăng nhập, tuyệt đối không thực thi lệnh thật) để thu thập IP thăm dò, từ điển dò mật khẩu và payload quét tự động.

- Nhóm 4: Phát hiện Xâm nhập, Giám sát Toàn vẹn & SIEM (IDS, FIM & DFIR)
Chuyển từ việc "bắt gói tin" sang phát hiện bất thường và tương quan sự kiện bảo mật.
mini-nids-engine (pnet hoặc pcap + aho-corasick + dashmap): Nâng cấp trực tiếp từ packet-sniffer-l2 (Nhóm 10) thành bộ phát hiện xâm nhập thụ động — cảnh báo port scan (tỷ lệ SYN bất thường), DNS bất thường (độ dài label/entropy cao nghi tunneling) và khớp mẫu chữ ký trên payload.
file-integrity-monitor (notify + blake3 + rusqlite): Công cụ FIM giám sát thư mục cấu hình/file thực thi theo thời gian thực, đối chiếu baseline băm BLAKE3 (dạng Merkle tree thư mục) để phát hiện sửa nội dung, thêm/xóa hoặc đổi quyền.
mini-siem-correlator (tokio + evtx + serde_json + regex): Bộ thu thập và tương quan log từ Windows Event Log (.evtx) hoặc syslog/auth log Linux theo tập luật đơn giản (kiểu Sigma) — gom chuỗi đăng nhập thất bại liên tiếp, bật/tắt dịch vụ lạ và xuất cảnh báo.

- Nhóm 5: An ninh Ứng dụng Web & API (Web/API AppSec)
Hiểu rõ lỗ hổng web từ góc nhìn công cụ kiểm toán tự động trên ứng dụng lab nội bộ.
jwt-auth-auditor (jsonwebtoken + base64 + hmac + reqwest): Công cụ rà soát cấu hình JWT trên API test (phát hiện alg: none, thiếu exp/iss/aud, nhầm lẫn HMAC/RSA và kiểm tra độ yếu secret key bằng wordlist cục bộ).
web-header-auditor (reqwest + url + scraper + serde_json): Trình quét thụ động đánh giá chính sách bảo mật HTTP (CSP, HSTS, X-Content-Type-Options, cờ cookie HttpOnly/Secure/SameSite, cấu hình CORS quá mở, lộ banner server) và xuất báo cáo JSON/Markdown.
mini-dast-crawler (reqwest + tokio + scraper + url): Crawler bất đồng bộ lập bản đồ route/form cho app lab (như OWASP Juice Shop hoặc DVWA), kiểm tra an toàn dấu hiệu Reflected XSS, Open Redirect và lỗi truy cập chéo tham số (IDOR cơ bản).

- Nhóm 6: Bảo mật Mã nguồn & Chuỗi cung ứng Phần mềm (SAST & Supply Chain)
Tự động hóa rà soát an toàn ngay trong pipeline CI/CD và trước khi git commit.
git-secret-scanner (walkdir + regex + aho-corasick + rayon): Công cụ quét API key, token, private key bị lộ trong mã nguồn song song nhiều luồng; kết hợp tính Shannon Entropy để giảm báo động giả và xuất mã lỗi dùng làm pre-commit hook.
rust-ast-security-linter (syn + walkdir + serde_json): Công cụ phân tích tĩnh (SAST) duyệt cây cú pháp AST của chính project Rust để thống kê khối unsafe, phát hiện Command::new ghép chuỗi đầu vào, unwrap() trong luồng xử lý request hoặc dùng hàm băm yếu (md5/sha1).
cargo-sbom-auditor (toml + serde + semver + sha2): Đọc Cargo.lock để sinh danh sách thành phần phần mềm (SBOM định dạng CycloneDX JSON rút gọn), phát hiện trùng nhiều phiên bản crate và đối chiếu offline với file JSON lỗ hổng/advisory đã biết.

- Nhóm 7: Phân tích Binary & Diệt mã độc Phòng thủ (Binary Triage & Static Analysis)
Làm việc trực tiếp với định dạng tệp thực thi PE/ELF/Mach-O, chữ ký và mã hợp ngữ.
bin-triage-inspector (goblin + sha2 + memmap2): Trình phân tích tĩnh ELF/PE/Mach-O — đọc header, liệt kê section kèm điểm entropy (phát hiện vùng bị nén/packed), thống kê hàm import/export nhạy cảm, rút chuỗi ASCII/UTF-16 và băm SHA-256.
mini-yara-scanner (memmap2 + aho-corasick + regex + rayon): Động cơ quét luật kiểu YARA rút gọn đa luồng — hỗ trợ khớp chuỗi văn bản, chuỗi byte hex có wildcard (??), regex và biểu thức điều kiện (AND/OR, kích thước file, magic bytes).
capstone-disasm-cli (goblin + capstone): Công cụ tháo gỡ mã máy x86_64/ARM cơ bản — xác định entry point/symbol trong file ELF hoặc PE, in mã hợp ngữ kèm đánh dấu các lệnh call, syscall/svc và chuỗi tham chiếu.

- Nhóm 8: Bảo mật Hệ điều hành & Cô lập Tiến trình (OS Security & Sandboxing)
Khai thác cơ chế bảo vệ sâu của kernel Linux và phân quyền Windows.
linux-mini-sandbox (nix + landlock + seccompiler): Bộ chạy tiến trình cô lập trên Linux kết hợp giới hạn quyền truy cập file bằng Landlock LSM, lọc lời gọi hệ thống bằng seccomp-bpf và giới hạn tài nguyên (rlimit/namespaces).
proc-anomaly-hunter (procfs trên Linux / windows-sys trên Windows): Trình quét tiến trình hệ thống tìm dấu hiệu bất thường như file thực thi đã bị xóa khỏi đĩa nhưng vẫn chạy (deleted binary), tiến trình chạy từ thư mục tạm (/tmp, %TEMP%) hoặc mở cổng lắng nghe lạ.
win-acl-hardening-audit (windows-sys + serde_json): Công cụ rà soát quyền NTFS/ACL của thư mục dịch vụ Windows, phát hiện cấu hình quyền ghi quá rộng (Everyone/Users có thể sửa binary/script hệ thống) hoặc đường dẫn service thiếu dấu ngoặc kép (unquoted service path).

- Nhóm 9: Fuzzing & Kiểm thử Độ bền Phần mềm (Fuzzing & Hardening)
Tận dụng sức mạnh an toàn bộ nhớ của Rust để săn lỗi logic, panic và DOS trên chính parser của bạn.
protocol-parser-fuzzer (arbitrary + libfuzzer-sys / cargo-fuzz): Viết fuzz harness cho các bộ giải mã nhị phân đã tự làm ở các nhóm trước (DNS, NTP, RTP/FU-A, NATS, PostgreSQL wire, Kafka, SMTP) để tìm lỗi panic!, cắt slice ngoài biên, tràn số nguyên và lặp vô hạn.
property-crypto-tester (proptest + sha2 + aes-gcm): Dùng property-based testing để kiểm chứng bất biến bảo mật: round-trip mã hóa/giải mã, lật ngẫu nhiên 1 bit ciphertext hoặc nonce phải luôn bị từ chối tag AEAD, và các hàm chuẩn hóa đường dẫn không thoát khỏi thư mục gốc (anti-traversal).
coverage-mutation-mini (std::process::Command + rand + sha2): Tự viết một mutation fuzzer thu nhỏ (lật bit, chèn magic bytes, cắt ghép buffer) gọi thử các binary CLI, bắt exit code crash/timeout và tự lưu input tối thiểu hóa để tái hiện lỗi.

- Nhóm 10: An ninh IoT, Firmware & Chuỗi Cập nhật An toàn (Embedded & IoT Security)
Kết nối lập trình hệ thống Rust với thiết bị phần cứng, ảnh firmware và giao tiếp nối tiếp.
signed-ota-updater (ed25519-dalek + sha2 + axum + reqwest): Hệ thống ký số và cập nhật firmware OTA an toàn — tạo manifest JSON, ký bằng Ed25519, kiểm tra mã băm SHA-256 và cơ chế anti-rollback (chặn nạp bản cũ hơn) trước khi kích hoạt, rất tiện test thực tế trên board như Orange Pi, ESP32 hoặc STM32.
firmware-image-carver (memmap2 + aho-corasick + sha2): Công cụ rà soát ảnh firmware nhúng .bin — dò magic signature (SquashFS, uImage, gzip, ELF, chứng chỉ PEM/DER), tính entropy theo block để nhận diện vùng mã hóa/nén/trống và tách chuỗi cấu hình đáng chú ý.
secure-serial-rpc (chacha20poly1305 + hmac + byteorder + tokio): Giao thức đóng khung điều khiển thiết bị qua UART/TCP — mã hóa AEAD, đính kèm sequence counter chống replay attack và hỗ trợ thiết kế lõi no_std để chạy phía vi điều khiển.

- 
Nhóm 11: Bảo mật Nhân Hệ điều hành & eBPF (Kernel Security & eBPF/XDP)
Mảnh đất mà Rust đang thay thế dần C nhờ bộ crate aya — viết chương trình chạy trực tiếp trong không gian nhân Linux không cần C toolchain.
xdp-ddos-mitigator (aya + aya-ebpf + tokio): Viết bộ lọc gói tin ở tầng XDP (eXpress Data Path) chặn SYN flood, IP blacklist và giới hạn tốc độ gói ngay tại driver card mạng trước khi gói tin chạm tới network stack của Linux.
ebpf-exec-monitor (aya + aya-ebpf + serde_json): Gắn hook vào tracepoint sched_process_exec / sys_enter_openat để giám sát mọi tiến trình sinh ra, phát hiện lệnh reverse shell hoặc truy cập file nhạy cảm (/etc/shadow, ~/.ssh) theo thời gian thực (mô hình Falco/Tetragon thu nhỏ).
ebpf-lsm-guard (aya + aya-ebpf): Khai thác BPF LSM (Linux Security Modules) để viết luật chặn chủ động ngay trong kernel — ví dụ chặn tiến trình không thuộc danh sách trắng mở socket ra ngoài hoặc sửa file cấu hình hệ thống.

Nhóm 12: Mô phỏng Tấn công, Red Team & Purple Team (Offensive Internals)
Hiểu cách công cụ tấn công hiện đại hoạt động (thực hành trong môi trường lab cô lập) để viết luật phát hiện chính xác hơn.
mini-c2-framework (tokio + snow + serde_json): Dựng kiến trúc Team Server + Agent (Beacon) giao tiếp bất đồng bộ có độ trễ ngẫu nhiên (sleep + jitter), mã hóa đầu cuối bằng Noise/TLS, hỗ trợ hàng đợi tác vụ và thu thập thông tin hệ thống cơ bản trong lab.
covert-channel-tunnel (tokio + trust-dns-proto hoặc socket2 + base32): Hiện thực kênh truyền dữ liệu ẩn qua DNS Tunneling (mã hóa payload vào subdomain TXT/A) và ICMP Tunneling để kiểm thử khả năng phát hiện của tường lửa/NIDS (đem test trực tiếp với mini-nids-engine ở Nhóm 4).
ad-ldap-auditor (ldap3 + tokio + serde_json): Công cụ kiểm toán cấu hình Active Directory / LDAP trong lab — truy vấn đối tượng người dùng/nhóm, phát hiện tài khoản bật DONT_REQ_PREAUTH (AS-REP Roasting), có SPN nhạy cảm (Kerberoasting) hoặc phân quyền ACL thừa.

Nhóm 13: Bảo mật Cloud-Native, Container & Kubernetes (Cloud & K8s Sec)
Rà soát bề mặt tấn công của hạ tầng container và cụm điều phối hiện đại.
oci-image-scanner (tar + flate2 + sha2 + serde_json): Giải nén trực tiếp các layer của Docker/OCI image (.tar), dựng lại cây tệp cuối cùng, quét file bí mật bị bỏ quên ở layer cũ, kiểm tra chạy bằng USER root và đối chiếu danh sách gói cài đặt.
k8s-rbac-auditor (kube + k8s-openapi + tokio): Kết nối tới cụm Kubernetes (Kind/k3s/Minikube) để vẽ đồ thị quyền RBAC, tự động cảnh báo các ClusterRole quá rộng (quyền secrets, pods/exec, escalate, impersonate) và pod chạy privileged: true.
container-escape-checker (procfs + nix + serde_json): Công cụ chạy bên trong container để tự đánh giá mức độ cô lập: kiểm tra Linux Capabilities (CAP_SYS_ADMIN, CAP_NET_RAW), mount nhạy cảm (/var/run/docker.sock, /proc/sysrq-trigger), seccomp profile và cgroup namespace.

Nhóm 14: An ninh AI / LLM & Agentic Guardrails (AI Security)
Mảng bảo mật mới nhất cho các hệ thống tích hợp mô hình ngôn ngữ lớn và AI Agent có quyền gọi công cụ/hệ điều hành.
llm-prompt-firewall (axum + reqwest + regex + aho-corasick): Reverse proxy đứng trước API của LLM để lọc Prompt Injection, ẩn dữ liệu nhạy cảm (PII Redaction: API key, email, số thẻ, đường dẫn nội bộ) trước khi gửi ra ngoài và kiểm duyệt output trả về.
agent-tool-sandbox (tokio + serde_json + globset): Lớp trung gian kiểm soát quyền gọi công cụ (Tool-Call Policy Engine) cho AI Agent — áp dụng whitelist thư mục/lệnh, giới hạn tốc độ gọi, yêu cầu xác nhận thủ công với hành động phá hủy và ghi audit log bất biến.
mcp-security-proxy (tokio + serde_json + sha2): Proxy kiểm toán giao thức MCP (Model Context Protocol) — phát hiện Tool Poisoning (mô tả công cụ bị chèn chỉ dẫn ẩn), kiểm tra thay đổi schema công cụ bằng hash (chống rug pull) và cô lập luồng dữ liệu giữa các server.

Nhóm 15: Mật mã Hậu Lượng Tử & Bằng chứng Không Kiến Thức (PQC & ZKP)
Đón đầu thế hệ mật mã tiếp theo chuẩn bị thay thế RSA/ECC truyền thống và bảo mật quyền riêng tư.
pqc-hybrid-handshake (ml-kem + x25519-dalek + hkdf + chacha20poly1305): Tự dựng giao thức trao đổi khóa lai kết hợp X25519 + ML-KEM-768 (Kyber) chuẩn NIST FIPS 203 — chống chiến lược "Harvest Now, Decrypt Later" của máy tính lượng tử.
pqc-code-signer (ml-dsa + sha2 + serde_json): Công cụ ký và xác minh chữ ký số cho tệp thực thi/bản phát hành bằng ML-DSA (Dilithium) chuẩn NIST FIPS 204, so sánh kích thước khóa/chữ ký và tốc độ với Ed25519.
zk-auth-prover (ark-groth16 + ark-bn254 + ark-r1cs-std): Xây dựng mạch Zero-Knowledge Proof (zk-SNARK) cơ bản cho phép Client chứng minh mình biết mật khẩu/bí mật khớp với hash công khai mà không bao giờ gửi bí mật đó lên Server.

Nhóm 16: Pháp y Số & Điều tra Bộ nhớ Chuyên sâu (Deep DFIR)
Đi sâu vào bằng chứng số ở tầng bộ nhớ RAM và cấu trúc hệ thống tệp trên đĩa.
memdump-scanner (memmap2 + aho-corasick + regex): Công cụ phân tích file dump bộ nhớ thô (.raw/.dmp) — dò tìm cấu trúc tiến trình, trích xuất URL, chuỗi khóa mã hóa (AES key schedule), lệnh lịch sử và file thực thi bị nạp trực tiếp trên RAM (fileless).
ntfs-mft-timeline (ntfs hoặc tự parse $MFT + chrono + csv): Đọc trực tiếp bảng $MFT trên phân vùng/ảnh đĩa NTFS để dựng dòng thời gian tệp tin (Super Timeline), phát hiện dấu hiệu giả mạo mốc thời gian (timestomping giữa $STANDARD_INFORMATION và $FILE_NAME).
win-artifact-collector (rusqlite + serde_json + walkdir): Bộ thu thập nhanh bằng chứng ứng cứu sự cố (triage) trên Windows/Linux — gom lịch sử trình duyệt (SQLite), khóa Run/Startup, Scheduled Tasks/cron, SSH authorized_keys và đóng gói kèm mã băm SHA-256 bảo toàn chuỗi chứng cứ (Chain of Custody).

Nhóm 17: Tự động hóa Dịch ngược & Hỗ trợ Phân tích Lỗ hổng (RE & Exploit Dev)
Xây dựng công cụ hỗ trợ nghiên cứu lỗ hổng phần mềm và tự động giải bài toán dịch ngược.
rop-gadget-finder (goblin + capstone + rayon): Quét các section có quyền thực thi (RX) trong binary ELF/PE, tìm ngược từ các lệnh ret / jmp / syscall để liệt kê và lọc danh sách ROP/JOP gadgets tốc độ cao.
mini-ptrace-debugger (nix + goblin + capstone): Tự viết trình gỡ lỗi dòng lệnh tối giản trên Linux dùng ptrace — đặt software breakpoint (0xCC / int3), chạy từng lệnh (single-step), đọc/ghi thanh ghi CPU và dump vùng nhớ stack/heap khi chương trình dừng.
z3-keygen-solver (z3 + goblin): Ứng dụng bộ giải ràng buộc SMT Solver (Z3) trong Rust để tự động giải ngược điều kiện rẽ nhánh của các bài crackme, kiểm tra khả năng chạm tới nhánh lỗi (reachability) hoặc sinh đầu vào vượt qua hàm kiểm tra phức tạp.

Nhóm 18: Bảo mật Phần cứng, Giao thức Bus & Không dây (Hardware, RF & Bus Sec)
Kết nối trực tiếp với thế giới nhúng, xe cộ và thiết bị không dây.
canbus-ids-monitor (socketcan + tokio): Giám sát mạng CAN Bus (test dễ dàng trên Linux với vcan0 ảo), học chu kỳ phát bình thường của từng Arbitration ID để phát hiện tấn công bơm gói (frame injection), giả mạo tín hiệu hoặc DoS bus.
ble-gatt-auditor (btleplug + tokio + serde_json): Quét thiết bị Bluetooth Low Energy (BLE) trong phòng lab, liệt kê toàn bộ GATT Services/Characteristics, kiểm tra các đặc tính cho phép đọc/ghi không cần ghép đôi/mã hóa và ghi lại cấu trúc giao tiếp.
timing-sidechannel-lab (statrs + rand): Công cụ thực nghiệm tấn công kênh kề thời gian (Timing Side-Channel) — đo hàng chục nghìn mẫu thời gian phản hồi ở mức nano-giây và dùng kiểm định thống kê (Welch's t-test) để chứng minh sự khác biệt giữa so sánh chuỗi thường (==) và so sánh thời gian hằng (ConstantTimeEq).