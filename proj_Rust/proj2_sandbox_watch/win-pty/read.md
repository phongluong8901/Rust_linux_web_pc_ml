Bắt đầu Project 1: Native Terminal Host & ConPTY Shell (win-pty).

Đây là đúng kiến trúc lõi mà Windows Terminal, VS Code Terminal và OpenSSH trên Windows dùng để chạy shell tương tác thật. Ta chia thành 5 bước thực chiến:

Bước 1: Tạo 2 cặp ống Win32 (CreatePipe) + khởi tạo & resize nhân ConPTY (CreatePseudoConsole).

Bước 2: Gắn ConPTY vào cấu trúc tiến trình cấp thấp (InitializeProcThreadAttributeList / UpdateProcThreadAttribute) và khởi chạy cmd.exe bằng CreateProcessW.

Bước 3: Đọc/ghi trực tiếp qua Win32 Pipe (ReadFile / WriteFile) để bắn lệnh vào shell và hứng luồng output kèm mã màu ANSI.

Bước 4: Bật Raw Mode + VT100 trên Windows Console (SetConsoleMode) để gõ tương tác trực tiếp (ăn Tab autocomplete, phím mũi tên, màu sắc, chạy được powershell, cls).

Bước 5: Xử lý Resize cửa sổ động + bắt Ctrl+C (SetConsoleCtrlHandler) và đóng gói thành win-pty.exe hoàn chỉnh.

# ---
Không hẳn — win-pty không phải là cmd.exe, mà là lớp vỏ chủ quản (Terminal Host) đứng bọc bên ngoài cmd.exe — đúng kiến trúc lõi của Windows Terminal, VS Code Terminal và OpenSSH Server trên Windows.

Phân biệt nhanh 2 tầng:

Shell (cmd.exe, powershell.exe, python): Là bộ não hiểu và thực thi lệnh (dir, cd, chạy script).

Terminal Host (win-pty): Không tự hiểu lệnh nào cả. Nó xin nhân Windows tạo ra một màn hình ảo (ConPTY), nhét bất kỳ shell nào vào trong, rồi biến toàn bộ màn hình + màu sắc + con trỏ của shell đó thành 2 ống byte thô (ReadFile / WriteFile).