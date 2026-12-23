Sang Project 3 (project cuối cùng của Nhóm 8 — OS Security & Sandboxing): win-acl-hardening-audit (windows-sys + serde_json) — công cụ rà soát bảo mật phân quyền Windows ở tầng Win32 API:

ACL-WRITE-01 (Overly Permissive NTFS ACL): Đọc trực tiếp DACL của tệp/thư mục bằng GetNamedSecurityInfoW, kiểm tra xem các nhóm quyền thấp (Everyone S-1-1-0, Authenticated Users S-1-5-11, BUILTIN\Users S-1-5-32-545) có bị cấp nhầm quyền ghi/sửa/toàn quyền (FILE_WRITE_DATA, GENERIC_WRITE, WRITE_DAC, GENERIC_ALL) hay không.
SVC-UNQUOTED-01 (Unquoted Service Path): Duyệt Registry HKLM\SYSTEM\CurrentControlSet\Services để phát hiện các dịch vụ có ImagePath chứa khoảng trắng nhưng không bọc trong dấu ngoặc kép " (lỗ hổng leo thang đặc quyền kinh điển trên Windows).
Tự động nối chuỗi kiểm toán: Khi quét services, công cụ trích xuất luôn đường dẫn tệp .exe của dịch vụ và kiểm tra chéo quyền NTFS ACL của tệp đó.

Lộ trình 2 bước cho win-acl-hardening-audit:

Bước 1: Dựng lõi đọc NTFS DACL (GetNamedSecurityInfoW) và quét Windows Services Registry (RegEnumKeyExW) phát hiện Unquoted Service Path + quyền ghi quá rộng.
Bước 2: Bổ sung quét đệ quy thư mục (walkdir), xuất báo cáo JSON (--json) và tự động sinh lệnh khắc phục (icacls).