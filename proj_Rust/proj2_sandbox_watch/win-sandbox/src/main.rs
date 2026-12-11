// // Bước 1: Nhốt tiến trình vào Job Object an toàn bằng CREATE_SUSPENDED

// use std::env; //Đọc các tham số dòng lệnh người dùng gõ vào sau cargo run -- ...
// use std::ffi::c_void; //Kiểu con trỏ không định kiểu (void* bên C), dùng khi truyền struct cấu hình vào hàm Win32 nhận con trỏ tổng quát.
// use std::mem::{size_of, zeroed}; //lấy kích thước (tính bằng byte) của một struct; zeroed khởi tạo struct Win32 với toàn bộ byte bằng 0.
// use std::ptr::{null, null_mut}; //Tạo con trỏ rỗng (NULL) chỉ-đọc và có-thể-ghi cho các tham số tùy chọn của Win32 API.
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE}; //Nạp kiểu HANDLE (tay cầm đối tượng nhân Windows), hàm CloseHandle (đóng handle) và GetLastError (lấy mã lỗi Win32 gần nhất).
// use windows_sys::Win32::System::JobObjects::{
//     //Nạp bộ API điều khiển Job Object:
//     AssignProcessToJobObject,
//     CreateJobObjectW,
//     JobObjectExtendedLimitInformation,
//     SetInformationJobObject,
//     JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
//     JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
// };
// //CreateJobObjectW: Xin nhân Windows tạo một Job Object mới.
// //SetInformationJobObject: Gắn luật giới hạn vào Job Object.
// //AssignProcessToJobObject: Nhốt một tiến trình vào trong Job Object.
// //JobObjectExtendedLimitInformation: Hằng số báo cho Windows biết ta sắp truyền struct giới hạn mở rộng.
// //JOBOBJECT_EXTENDED_LIMIT_INFORMATION: Struct chứa các quy tắc giới hạn (RAM, số tiến trình, cờ tự hủy...).
// //JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: Cờ ra lệnh giết sạch mọi tiến trình trong Job khi handle Job bị đóng.
// use windows_sys::Win32::System::Threading::{
//     //Nạp bộ API tạo và điều khiển tiến trình:
//     CreateProcessW,
//     GetExitCodeProcess,
//     ResumeThread,
//     WaitForSingleObject,
//     CREATE_SUSPENDED,
//     INFINITE,
//     PROCESS_INFORMATION,
//     STARTUPINFOW,
// };

// // /CreateProcessW, STARTUPINFOW, PROCESS_INFORMATION: Tạo tiến trình mới trên Windows.
// //CREATE_SUSPENDED: Cờ đóng băng luồng chính của tiến trình ngay khi vừa tạo.
// //WaitForSingleObject, INFINITE: Đứng đợi vô thời hạn cho tới khi tiến trình kết thúc.
// //ResumeThread: Mở băng luồng để tiến trình bắt đầu chạy.
// //GetExitCodeProcess: Đọc mã thoát (exit code) của tiến trình sau khi nó dừng.

// fn main() {
//     // Lấy lệnh cần chạy từ tham số CLI (vd: `cargo run -- cmd.exe /C echo Hello Sandbox`)
//     //Lấy danh sách tham số dòng lệnh, gọi .skip(1) để bỏ qua tên file thực thi (win-sandbox.exe), rồi gom phần còn lại vào Vec<String>.
//     let args: Vec<String> = env::args().skip(1).collect();
//     //Nếu không truyền tham số nào thì chạy mặc định cmd.exe /C whoami; nếu có (vd notepad.exe) thì ghép các từ lại bằng dấu cách thành chuỗi lệnh hoàn chỉnh.
//     let cmd_str = if args.is_empty() {
//         "cmd.exe /C whoami".to_string()
//     } else {
//         args.join(" ")
//     };

//     //Bắt đầu khối unsafe vì toàn bộ lời gọi sang kernel32.dll (Win32 FFI) và zeroed() nằm ngoài phạm vi kiểm soát an toàn của trình biên dịch Rust.
//     unsafe {
//         // =====================================================================
//         // KHỐI 1: TẠO JOB OBJECT & GẮN LUẬT "TỰ HỦY CẢ CÂY TIẾN TRÌNH"
//         // =====================================================================
//         let h_job: HANDLE = CreateJobObjectW(null(), null()); //Yêu cầu nhân Windows tạo một Job Object ẩn danh (tham số 1 null() = quyền bảo mật mặc định, tham số 2 null() = không đặt tên toàn cục).
//         if h_job.is_null() {
//             //Nếu tạo thất bại, Windows trả về con trỏ rỗng (NULL), ta gọi GetLastError() lấy mã lỗi và dừng chương trình.
//             panic!("CreateJobObjectW lỗi: {}", GetLastError());
//         }

//         // Cấu hình cờ KILL_ON_JOB_CLOSE:
//         // Hễ win-sandbox tắt (hoặc bị Ctrl+C/crash), nhân Windows lập tức giết sạch
//         // tiến trình chính lẫn toàn bộ tiến trình con nó đẻ ra.
//         let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed(); //Khởi tạo struct cấu hình giới hạn với toàn bộ trường bằng 0.
//         info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE; //Bật cờ KILL_ON_JOB_CLOSE để nhân Windows tự động hủy toàn bộ tiến trình thuộc Job ngay khi h_job đóng lại.

//         //Đẩy struct info xuống cho nhân Windows áp dụng lên h_job
//         let ok_set = SetInformationJobObject(
//             h_job,
//             JobObjectExtendedLimitInformation,
//             &info as *const _ as *const c_void, //Ép địa chỉ của info thành con trỏ void* theo đúng chữ ký hàm C.
//             size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32, //Báo chính xác số byte của struct để nhân OS đọc đúng kích thước bộ nhớ.
//         );
//         if ok_set == 0 {
//             panic!("SetInformationJobObject lỗi: {}", GetLastError());
//         }
//         println!(
//             "[OK] Đã tạo Job Object (Handle = {:?}) với cờ KILL_ON_JOB_CLOSE.",
//             h_job
//         );

//         // =====================================================================
//         // KHỐI 2: PHÓNG TIẾN TRÌNH Ở TRẠNG THÁI TREO (CREATE_SUSPENDED)
//         // =====================================================================
//         //Khởi tạo cấu trúc thông tin khởi chạy tiến trình bằng 0.
//         let mut si: STARTUPINFOW = zeroed();
//         si.cb = size_of::<STARTUPINFOW>() as u32; //Bắt buộc điền kích thước struct vào trường cb (count of bytes) để Windows nhận diện đúng phiên bản cấu trúc STARTUPINFOW.
//         let mut pi: PROCESS_INFORMATION = zeroed(); //Struct rỗng để Windows điền kết quả trả về sau khi tạo tiến trình (gồm hProcess, hThread, dwProcessId)
//         let mut cmd_line: Vec<u16> = format!("{}\0", cmd_str).encode_utf16().collect(); //Chuyển chuỗi lệnh UTF-8 của Rust sang mảng UTF-16 có ký tự kết thúc \0 (wide-string) theo chuẩn Win32 bản W. Phải là mut vì CreateProcessW có thể sửa tạm mảng này trong lúc phân tách tham số.

//         // Tiến trình được tạo ra nhưng luồng chính bị đóng băng ngay ở dòng lệnh CPU đầu tiên
//         //Tạo tiến trình mới với cờ CREATE_SUSPENDED: nhân Windows nạp file .exe vào RAM, tạo PID và luồng chính nhưng đóng băng ngay lập tức, chưa cho chạy bất kỳ lệnh CPU nào.
//         let ok_proc = CreateProcessW(
//             null(),
//             cmd_line.as_mut_ptr(),
//             null(),
//             null(),
//             0,
//             CREATE_SUSPENDED,
//             null(),
//             null(),
//             &si,
//             &mut pi,
//         );
//         if ok_proc == 0 {
//             panic!("CreateProcessW lỗi: {}", GetLastError());
//         }
//         println!(
//             "[OK] Đã tạo tiến trình ở trạng thái SUSPENDED (PID = {}).",
//             pi.dwProcessId
//         );

//         // =====================================================================
//         // KHỐI 3: NHỐT VÀO JOB OBJECT RỒI MỚI MỞ KHÓA CHO CHẠY
//         // =====================================================================
//         if AssignProcessToJobObject(h_job, pi.hProcess) == 0 {
//             //Gắn handle tiến trình pi.hProcess vào trong h_job trong lúc nó vẫn đang bị đóng băng (triệt tiêu hoàn toàn nguy cơ tiến trình kịp chạy trước khi bị nhốt).
//             panic!("AssignProcessToJobObject lỗi: {}", GetLastError());
//         }
//         println!(
//             "[OK] Đã nhốt PID {} vào Job Object. Bắt đầu cho chạy...",
//             pi.dwProcessId
//         );

//         // Mở băng luồng chính để tiến trình bắt đầu thực thi bên trong "lồng"
//         //Gỡ trạng thái đóng băng cho luồng chính pi.hThread để tiến trình bắt đầu chạy thật sự bên trong Job. Hàm ResumeThread trả về u32::MAX (-1 dạng unsigned) nếu thất bại.
//         if ResumeThread(pi.hThread) == u32::MAX {
//             panic!("ResumeThread lỗi: {}", GetLastError());
//         }

//         // =====================================================================
//         // KHỐI 4: ĐỢI TIẾN TRÌNH KẾT THÚC & DỌN DẸP HANDLE
//         // =====================================================================
//         WaitForSingleObject(pi.hProcess, INFINITE); //Luồng chính của win-sandbox ngủ chờ cho tới khi tiến trình con chạy xong hẳn (hoặc bị đóng).
//         let mut exit_code: u32 = 0; //Hỏi nhân Windows xem tiến trình con thoát với mã trạng thái nào (0 thường là thành công).
//         GetExitCodeProcess(pi.hProcess, &mut exit_code);
//         println!("\n[OK] Tiến trình thoát với Exit Code = {}", exit_code);

//         //Đóng handle luồng và tiến trình con để tránh rò rỉ tài nguyên nhân OS.
//         CloseHandle(pi.hThread);
//         CloseHandle(pi.hProcess);
//         //Đóng handle của Job Object. Do có cờ KILL_ON_JOB_CLOSE, nếu tiến trình con lúc nãy có đẻ thêm tiến trình cháu chạy ngầm, nhân Windows sẽ quét sạch toàn bộ ngay tại dòng này.
//         CloseHandle(h_job); // Đóng Job Handle -> kích hoạt dọn sạch mọi process con còn sót
//     }
// }

// // Chạy thử Bước 1:
// // Chạy mặc định:

// // PowerShell

// // cargo run
// // Test thử tính năng tự hủy tiến trình khi bấm Ctrl+C:

// // PowerShell

// // cargo run -- notepad.exe

// //cargo run -- winver.exe

// //cargo run -- cmd.exe /C ping -t 127.0.0.1
// // Cửa sổ Notepad sẽ bật lên. Bạn quay lại PowerShell bấm Ctrl + C để giết win-sandbox — quan sát xem Notepad có tự động biến mất ngay lập tức theo không nhé!

// // Tại sao bắt buộc phải dùng CREATE_SUSPENDED rồi mới AssignProcessToJobObject?
// // Nếu chạy bình thường rồi mới gọi AssignProcessToJobObject, sẽ xuất hiện lỗ hổng Race Condition: trong vài mili-giây trước khi bị nhốt vào Job, tiến trình độc hại có thể kịp chạy code và đẻ ra một tiến trình con thoát khỏi vòng kiểm soát. Treo nó bằng CREATE_SUSPENDED đảm bảo nó chưa kịp chạy dù chỉ 1 lệnh máy trước khi bị khóa vào Job.

// // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE giải quyết bài toán tiến trình mồ côi (Orphan Process):
// // Bình thường trên Windows, nếu bạn dùng std::process::Command chạy một script rồi bấm Ctrl+C tắt chương trình cha, các tiến trình con (như python.exe hoặc chrome.exe do script đó gọi ra) vẫn sống ngầm ăn RAM. Với cờ này, chỉ cần h_job bị đóng (kể cả khi win-sandbox bị kill đột ngột), nhân Windows lập tức quét sạch cả cây tiến trình.

// ---Sang Bước 2: Ép trần RAM cứng, bóp % CPU và chặn đẻ tiến trình con (chống fork-bomb).

// Trần RAM cứng (ProcessMemoryLimit): Ví dụ khóa tối đa 50 MB. Tiến trình xin vượt ngưỡng sẽ bị nhân Windows từ chối cấp phát ngay lập tức (MemoryError / crash).
// Chặn đẻ tiến trình con (ActiveProcessLimit = 1): Chỉ cho phép đúng 1 tiến trình sống trong Job. Nếu nó cố gọi CreateProcess đẻ thêm con (fork-bomb), nhân Windows lập tức chặn đứng.
// Bóp trần CPU (JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP): Giới hạn cứng tối đa 20% CPU toàn hệ thống (đơn vị của Windows là 1/100 phần trăm
// →
// → 20% = 2000).

// use std::env;
// use std::ffi::c_void;
// use std::mem::{size_of, zeroed};
// use std::ptr::{null, null_mut};
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
// use windows_sys::Win32::System::JobObjects::{
//     AssignProcessToJobObject, CreateJobObjectW, JobObjectCpuRateControlInformation,
//     JobObjectExtendedLimitInformation, SetInformationJobObject,
//     JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
//     JOB_OBJECT_CPU_RATE_CONTROL_ENABLE, JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
//     JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
//     JOB_OBJECT_LIMIT_PROCESS_MEMORY,
// };
// use windows_sys::Win32::System::Threading::{
//     CreateProcessW, GetExitCodeProcess, ResumeThread, WaitForSingleObject, CREATE_SUSPENDED,
//     INFINITE, PROCESS_INFORMATION, STARTUPINFOW,
// };

// fn main() {
//     let args: Vec<String> = env::args().skip(1).collect();
//     let cmd_str = if args.is_empty() {
//         "cmd.exe /C whoami".to_string()
//     } else {
//         args.join(" ")
//     };

//     // Cấu hình ngưỡng giới hạn cho Sandbox
//     let max_ram_mb: usize = 50; // Trần RAM cứng: 50 MB
//     let max_cpu_percent: u32 = 20; // Trần CPU cứng: 20%
//     let max_processes: u32 = 1; // Chỉ cho phép tối đa 1 tiến trình (chặn đẻ con)

//     unsafe {
//         // =====================================================================
//         // KHỐI 1: TẠO JOB OBJECT
//         // =====================================================================
//         let h_job: HANDLE = CreateJobObjectW(null(), null());
//         if h_job.is_null() {
//             panic!("CreateJobObjectW lỗi: {}", GetLastError());
//         }

//         // =====================================================================
//         // KHỐI 2: ÁP LUẬT RAM + SỐ TIẾN TRÌNH + TỰ HỦY KHI ĐÓNG JOB
//         // =====================================================================
//         let mut ext_info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
//         ext_info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
//             | JOB_OBJECT_LIMIT_PROCESS_MEMORY
//             | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;

//         // Giới hạn RAM tính bằng Byte
//         ext_info.ProcessMemoryLimit = max_ram_mb * 1024 * 1024;
//         // Giới hạn tổng số tiến trình sống đồng thời trong Job
//         ext_info.BasicLimitInformation.ActiveProcessLimit = max_processes;

//         let ok_ext = SetInformationJobObject(
//             h_job,
//             JobObjectExtendedLimitInformation,
//             &ext_info as *const _ as *const c_void,
//             size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
//         );
//         if ok_ext == 0 {
//             panic!(
//                 "SetInformationJobObject (RAM/Process) lỗi: {}",
//                 GetLastError()
//             );
//         }

//         // =====================================================================
//         // KHỐI 3: ÁP LUẬT BÓP TRẦN % CPU (HARD CAP)
//         // =====================================================================
//         let mut cpu_info: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = zeroed();
//         // ENABLE + HARD_CAP: ép trần cứng, không cho phép mượn thêm CPU kể cả khi máy rảnh
//         cpu_info.ControlFlags =
//             JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
//         // Đơn vị là 1/100 phần trăm (100% = 10000, 20% = 2000)
//         cpu_info.Anonymous.CpuRate = max_cpu_percent * 100;

//         let ok_cpu = SetInformationJobObject(
//             h_job,
//             JobObjectCpuRateControlInformation,
//             &cpu_info as *const _ as *const c_void,
//             size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
//         );
//         if ok_cpu == 0 {
//             panic!("SetInformationJobObject (CPU) lỗi: {}", GetLastError());
//         }

//         println!(
//             "[Sandbox] Luật đã bật: RAM <= {} MB | CPU <= {}% | Max Processes = {}",
//             max_ram_mb, max_cpu_percent, max_processes
//         );

//         // =====================================================================
//         // KHỐI 4: PHÓNG TIẾN TRÌNH TREO -> NHỐT VÀO JOB -> MỞ KHÓA CHẠY
//         // =====================================================================
//         let mut si: STARTUPINFOW = zeroed();
//         si.cb = size_of::<STARTUPINFOW>() as u32;
//         let mut pi: PROCESS_INFORMATION = zeroed();
//         let mut cmd_line: Vec<u16> = format!("{}\0", cmd_str).encode_utf16().collect();

//         if CreateProcessW(
//             null(),
//             cmd_line.as_mut_ptr(),
//             null(),
//             null(),
//             0,
//             CREATE_SUSPENDED,
//             null(),
//             null(),
//             &si,
//             &mut pi,
//         ) == 0
//         {
//             panic!("CreateProcessW lỗi: {}", GetLastError());
//         }

//         if AssignProcessToJobObject(h_job, pi.hProcess) == 0 {
//             panic!("AssignProcessToJobObject lỗi: {}", GetLastError());
//         }

//         if ResumeThread(pi.hThread) == u32::MAX {
//             panic!("ResumeThread lỗi: {}", GetLastError());
//         }

//         // =====================================================================
//         // KHỐI 5: ĐỢI KẾT THÚC & DỌN DẸP
//         // =====================================================================
//         WaitForSingleObject(pi.hProcess, INFINITE);
//         let mut exit_code: u32 = 0;
//         GetExitCodeProcess(pi.hProcess, &mut exit_code);
//         println!(
//             "\n[Sandbox] PID {} thoát với Exit Code = {}",
//             pi.dwProcessId, exit_code
//         );

//         CloseHandle(pi.hThread);
//         CloseHandle(pi.hProcess);
//         CloseHandle(h_job);
//     }
// }

// // 3 bài test thực chiến để thấy nhân Windows ra tay ngay:
// // Test chặn đẻ tiến trình con (ActiveProcessLimit = 1):

// // PowerShell

// // cargo run -- cmd.exe /C whoami
// // Bản thân cmd.exe đã chiếm suất 1/1. Khi nó cố đẻ thêm tiến trình con whoami.exe, nhân Windows sẽ chặn đứng và báo lỗi không tạo được tiến trình.

// // Test ép trần RAM 50 MB (dùng Python xin 100 MB):

// // PowerShell

// // cargo run -- python -c "a = bytearray(100 * 1024 * 1024); print('OK')"
// // Python sẽ văng ngay MemoryError (hoặc thoát với mã lỗi khác 0) thay vì ăn được 100 MB RAM.

// // Test bóp trần CPU 20%:

// // PowerShell

// // cargo run -- python -c "while True: pass"
// // Mở Task Manager xem tiến trình python.exe — dù chạy vòng lặp vô tận đốt CPU, nó sẽ bị nhân Windows ghìm chặt dưới ngưỡng 20% (test xong bấm Ctrl + C để giết sạch)

// ---Sang Bước 3: Hạ quyền bảo mật bằng Restricted Token + Low Integrity Level (S-1-16-4096).
// Job Object ở Bước 2 mới chỉ khóa tài nguyên (RAM/CPU/Process), còn tiến trình bên trong vẫn mang quyền user hiện tại của bạn — nghĩa là nó vẫn đọc/xóa được file trong Documents, Desktop, hay sửa Registry của bạn.

// Ở Bước 3, ta tước sạch quyền đặc biệt bằng CreateRestrictedToken và ép tiến trình xuống mức Low Integrity Level (đúng cơ chế cách ly của Chrome/Edge trên Windows):

// Nhân bản Token hiện tại và tước mọi đặc quyền (DISABLE_MAX_PRIVILEGE).

// Gắn nhãn Low Mandatory Level (S-1-16-4096) vào Token.

// Thay CreateProcessW bằng CreateProcessAsUserW để ép tiến trình chạy dưới Token đã bị hạ quyền này.

// use std::env;
// use std::ffi::c_void;
// use std::mem::{size_of, zeroed};
// use std::ptr::{null, null_mut};
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, HANDLE};
// use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
// use windows_sys::Win32::Security::{
//     CreateRestrictedToken, GetLengthSid, SetTokenInformation, TokenIntegrityLevel,
//     DISABLE_MAX_PRIVILEGE, PSID, SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY,
//     TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
// };
// use windows_sys::Win32::System::JobObjects::{
//     AssignProcessToJobObject, CreateJobObjectW, JobObjectCpuRateControlInformation,
//     JobObjectExtendedLimitInformation, SetInformationJobObject,
//     JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
//     JOB_OBJECT_CPU_RATE_CONTROL_ENABLE, JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
//     JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
//     JOB_OBJECT_LIMIT_PROCESS_MEMORY,
// };
// use windows_sys::Win32::System::Threading::{
//     CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, ResumeThread,
//     WaitForSingleObject, CREATE_SUSPENDED, INFINITE, PROCESS_INFORMATION, STARTUPINFOW,
// };

// const SE_GROUP_INTEGRITY: u32 = 0x0000_0020;

// // =========================================================================
// // HÀM TẠO TOKEN BỊ HẠ QUYỀN (RESTRICTED + LOW INTEGRITY LEVEL)
// // =========================================================================
// unsafe fn create_low_integrity_token() -> Result<HANDLE, u32> {
//     // 1. Mở Token của chính tiến trình win-sandbox hiện tại
//     let mut h_token: HANDLE = zeroed();
//     let access = TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT;
//     if OpenProcessToken(GetCurrentProcess(), access, &mut h_token) == 0 {
//         return Err(GetLastError());
//     }

//     // 2. Tạo bản sao Token đã bị tước sạch mọi đặc quyền (DISABLE_MAX_PRIVILEGE)
//     let mut h_restricted: HANDLE = zeroed();
//     let ok_res = CreateRestrictedToken(
//         h_token,
//         DISABLE_MAX_PRIVILEGE,
//         0,
//         null(),
//         0,
//         null(),
//         0,
//         null(),
//         &mut h_restricted,
//     );
//     CloseHandle(h_token); // Đóng token gốc ngay sau khi nhân bản xong
//     if ok_res == 0 {
//         return Err(GetLastError());
//     }

//     // 3. Chuyển chuỗi SID "S-1-16-4096" (Low Integrity Level) thành cấu trúc PSID của Windows
//     let low_sid_str: Vec<u16> = "S-1-16-4096\0".encode_utf16().collect();
//     let mut low_sid: PSID = null_mut();
//     if ConvertStringSidToSidW(low_sid_str.as_ptr(), &mut low_sid) == 0 {
//         CloseHandle(h_restricted);
//         return Err(GetLastError());
//     }

//     // 4. Gắn nhãn Low Integrity vào Restricted Token
//     let tml = TOKEN_MANDATORY_LABEL {
//         Label: SID_AND_ATTRIBUTES {
//             Sid: low_sid,
//             Attributes: SE_GROUP_INTEGRITY,
//         },
//     };
//     let info_len = size_of::<TOKEN_MANDATORY_LABEL>() + GetLengthSid(low_sid) as usize;
//     let ok_set = SetTokenInformation(
//         h_restricted,
//         TokenIntegrityLevel,
//         &tml as *const _ as *const c_void,
//         info_len as u32,
//     );

//     // Giải phóng bộ nhớ SID do ConvertStringSidToSidW cấp phát
//     LocalFree(low_sid as _);

//     if ok_set == 0 {
//         CloseHandle(h_restricted);
//         return Err(GetLastError());
//     }

//     Ok(h_restricted)
// }

// fn main() {
//     let args: Vec<String> = env::args().skip(1).collect();
//     let cmd_str = if args.is_empty() {
//         "cmd.exe /C whoami /groups".to_string()
//     } else {
//         args.join(" ")
//     };

//     let max_ram_mb: usize = 50;
//     let max_cpu_percent: u32 = 20;
//     let max_processes: u32 = 5;

//     unsafe {
//         // =====================================================================
//         // KHỐI 1: TẠO JOB OBJECT & ÁP LUẬT RAM / CPU / PROCESS
//         // =====================================================================
//         let h_job: HANDLE = CreateJobObjectW(null(), null());
//         if h_job.is_null() {
//             panic!("CreateJobObjectW lỗi: {}", GetLastError());
//         }

//         let mut ext_info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
//         ext_info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
//             | JOB_OBJECT_LIMIT_PROCESS_MEMORY
//             | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
//         ext_info.ProcessMemoryLimit = max_ram_mb * 1024 * 1024;
//         ext_info.BasicLimitInformation.ActiveProcessLimit = max_processes;

//         if SetInformationJobObject(
//             h_job,
//             JobObjectExtendedLimitInformation,
//             &ext_info as *const _ as *const c_void,
//             size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
//         ) == 0
//         {
//             panic!(
//                 "SetInformationJobObject (RAM/Process) lỗi: {}",
//                 GetLastError()
//             );
//         }

//         let mut cpu_info: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = zeroed();
//         cpu_info.ControlFlags =
//             JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
//         cpu_info.Anonymous.CpuRate = max_cpu_percent * 100;

//         if SetInformationJobObject(
//             h_job,
//             JobObjectCpuRateControlInformation,
//             &cpu_info as *const _ as *const c_void,
//             size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
//         ) == 0
//         {
//             panic!("SetInformationJobObject (CPU) lỗi: {}", GetLastError());
//         }

//         // =====================================================================
//         // KHỐI 2: TẠO RESTRICTED TOKEN (LOW INTEGRITY LEVEL)
//         // =====================================================================
//         let h_low_token = create_low_integrity_token().expect("Lỗi tạo Low Integrity Token");
//         println!(
//             "[Sandbox] RAM <= {} MB | CPU <= {}% | Integrity = LOW (S-1-16-4096)",
//             max_ram_mb, max_cpu_percent
//         );

//         // =====================================================================
//         // KHỐI 3: PHÓNG TIẾN TRÌNH DƯỚI TOKEN HẠ QUYỀN (CreateProcessAsUserW)
//         // =====================================================================
//         let mut si: STARTUPINFOW = zeroed();
//         si.cb = size_of::<STARTUPINFOW>() as u32;
//         let mut pi: PROCESS_INFORMATION = zeroed();
//         let mut cmd_line: Vec<u16> = format!("{}\0", cmd_str).encode_utf16().collect();

//         if CreateProcessAsUserW(
//             h_low_token, // Ép tiến trình chạy dưới Token đã hạ quyền
//             null(),
//             cmd_line.as_mut_ptr(),
//             null(),
//             null(),
//             0,
//             CREATE_SUSPENDED,
//             null(),
//             null(),
//             &si,
//             &mut pi,
//         ) == 0
//         {
//             panic!("CreateProcessAsUserW lỗi: {}", GetLastError());
//         }

//         if AssignProcessToJobObject(h_job, pi.hProcess) == 0 {
//             panic!("AssignProcessToJobObject lỗi: {}", GetLastError());
//         }

//         if ResumeThread(pi.hThread) == u32::MAX {
//             panic!("ResumeThread lỗi: {}", GetLastError());
//         }

//         // =====================================================================
//         // KHỐI 4: ĐỢI KẾT THÚC & DỌN DẸP
//         // =====================================================================
//         WaitForSingleObject(pi.hProcess, INFINITE);
//         let mut exit_code: u32 = 0;
//         GetExitCodeProcess(pi.hProcess, &mut exit_code);
//         println!(
//             "\n[Sandbox] PID {} thoát với Exit Code = {}",
//             pi.dwProcessId, exit_code
//         );

//         CloseHandle(pi.hThread);
//         CloseHandle(pi.hProcess);
//         CloseHandle(h_low_token);
//         CloseHandle(h_job);
//     }
// }

// // 2 bài test chứng minh Sandbox đã khóa quyền ghi thật sự:
// // Soi mức Integrity của tiến trình vừa tạo:

// // PowerShell

// // cargo run
// // Nhìn dòng cuối cùng trong output của whoami /groups: bạn sẽ thấy Mandatory Label\Low Mandatory Level (bình thường của bạn là Medium Mandatory Level).

// // Thử ghi file ra thư mục hiện tại (hoặc Desktop):

// // PowerShell

// // cargo run -- cmd.exe /C "echo hack > test_hack.txt"
// // Nhân Windows sẽ chặn đứng và báo Access is denied. — tiến trình bên trong Sandbox không thể ghi hay sửa bất kỳ file nào thuộc mức Medium/High của bạn!

// ---Sang Bước 4 (Bước cuối của win-sandbox): Thêm Timeout tự diệt tiến trình treo & Đọc thống kê tài nguyên thật từ nhân Windows (QueryInformationJobObject).

// Một sandbox chạy code không tin cậy (như code do AI sinh ra hoặc script lạ) ngoài khóa RAM/CPU/quyền ghi còn bắt buộc có đồng hồ đếm ngược (Timeout) để diệt vòng lặp vô tận và bảng đo lường để biết tiến trình đó đã ngốn bao nhiêu RAM/CPU trước khi thoát.

use std::env;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, HANDLE, WAIT_TIMEOUT};
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows_sys::Win32::Security::{
    CreateRestrictedToken, GetLengthSid, SetTokenInformation, TokenIntegrityLevel,
    DISABLE_MAX_PRIVILEGE, PSID, SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
    JobObjectCpuRateControlInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
    JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, ResumeThread,
    WaitForSingleObject, CREATE_SUSPENDED, PROCESS_INFORMATION, STARTUPINFOW,
};

const SE_GROUP_INTEGRITY: u32 = 0x0000_0020;

// =========================================================================
// KHỐI 1: TẠO SECURITY TOKEN HẠ QUYỀN (RESTRICTED + LOW INTEGRITY LEVEL)
// =========================================================================
unsafe fn create_low_integrity_token() -> Result<HANDLE, u32> {
    let mut h_token: HANDLE = zeroed();
    let access = TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT;
    if OpenProcessToken(GetCurrentProcess(), access, &mut h_token) == 0 {
        return Err(GetLastError());
    }

    // Tước sạch đặc quyền quản trị / hệ thống
    let mut h_restricted: HANDLE = zeroed();
    let ok_res = CreateRestrictedToken(
        h_token,
        DISABLE_MAX_PRIVILEGE,
        0,
        null(),
        0,
        null(),
        0,
        null(),
        &mut h_restricted,
    );
    CloseHandle(h_token);
    if ok_res == 0 {
        return Err(GetLastError());
    }

    // Gắn nhãn S-1-16-4096 (Low Integrity) để chặn ghi file & Registry của user
    let low_sid_str: Vec<u16> = "S-1-16-4096\0".encode_utf16().collect();
    let mut low_sid: PSID = null_mut();
    if ConvertStringSidToSidW(low_sid_str.as_ptr(), &mut low_sid) == 0 {
        CloseHandle(h_restricted);
        return Err(GetLastError());
    }

    let tml = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: low_sid,
            Attributes: SE_GROUP_INTEGRITY,
        },
    };
    let info_len = size_of::<TOKEN_MANDATORY_LABEL>() + GetLengthSid(low_sid) as usize;
    let ok_set = SetTokenInformation(
        h_restricted,
        TokenIntegrityLevel,
        &tml as *const _ as *const c_void,
        info_len as u32,
    );
    LocalFree(low_sid as _);

    if ok_set == 0 {
        CloseHandle(h_restricted);
        return Err(GetLastError());
    }

    Ok(h_restricted)
}

// =========================================================================
// KHỐI 2: HÀM CHÍNH — THIẾT LẬP SANDBOX, TIMEOUT VÀ ĐỌC THỐNG KÊ KERNEL
// =========================================================================
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd_str = if args.is_empty() {
        "cmd.exe /C whoami".to_string()
    } else {
        args.join(" ")
    };

    // Cấu hình luật cho Sandbox
    let max_ram_mb: usize = 64; // Trần RAM cứng: 64 MB
    let max_cpu_percent: u32 = 25; // Trần CPU cứng: 25%
    let max_processes: u32 = 5; // Tối đa 5 tiến trình trong cây
    let timeout_ms: u32 = 3000; // Timeout: tối đa 3 giây (3000 ms)

    unsafe {
        // --- 2.1. Tạo Job Object & áp luật RAM + Process + Auto-Kill ---
        let h_job: HANDLE = CreateJobObjectW(null(), null());
        if h_job.is_null() {
            panic!("CreateJobObjectW lỗi: {}", GetLastError());
        }

        let mut ext_info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        ext_info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        ext_info.ProcessMemoryLimit = max_ram_mb * 1024 * 1024;
        ext_info.BasicLimitInformation.ActiveProcessLimit = max_processes;

        if SetInformationJobObject(
            h_job,
            JobObjectExtendedLimitInformation,
            &ext_info as *const _ as *const c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            panic!(
                "SetInformationJobObject (RAM/Process) lỗi: {}",
                GetLastError()
            );
        }

        // --- 2.2. Áp luật bóp trần % CPU ---
        let mut cpu_info: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = zeroed();
        cpu_info.ControlFlags =
            JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
        cpu_info.Anonymous.CpuRate = max_cpu_percent * 100;

        if SetInformationJobObject(
            h_job,
            JobObjectCpuRateControlInformation,
            &cpu_info as *const _ as *const c_void,
            size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
        ) == 0
        {
            panic!("SetInformationJobObject (CPU) lỗi: {}", GetLastError());
        }

        // --- 2.3. Tạo Token hạ quyền & phóng tiến trình ở trạng thái treo ---
        let h_low_token = create_low_integrity_token().expect("Lỗi tạo Low Integrity Token");

        let mut si: STARTUPINFOW = zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = zeroed();
        let mut cmd_line: Vec<u16> = format!("{}\0", cmd_str).encode_utf16().collect();

        if CreateProcessAsUserW(
            h_low_token,
            null(),
            cmd_line.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_SUSPENDED,
            null(),
            null(),
            &si,
            &mut pi,
        ) == 0
        {
            panic!("CreateProcessAsUserW lỗi: {}", GetLastError());
        }

        // Nhốt vào Job trước rồi mới mở băng cho chạy
        if AssignProcessToJobObject(h_job, pi.hProcess) == 0 {
            panic!("AssignProcessToJobObject lỗi: {}", GetLastError());
        }
        if ResumeThread(pi.hThread) == u32::MAX {
            panic!("ResumeThread lỗi: {}", GetLastError());
        }

        // --- 2.4. [MỚI] Chờ có giới hạn thời gian (Timeout) ---
        let wait_status = WaitForSingleObject(pi.hProcess, timeout_ms);
        let timed_out = wait_status == WAIT_TIMEOUT;
        if timed_out {
            // Hết giờ mà chưa xong -> ra lệnh cho nhân Windows giết sạch cả Job ngay lập tức
            TerminateJobObject(h_job, 137);
        }

        let mut exit_code: u32 = 0;
        GetExitCodeProcess(pi.hProcess, &mut exit_code);

        // --- 2.5. [MỚI] Hỏi nhân Windows thống kê tài nguyên thật của cả Job ---
        let mut acct_info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = zeroed();
        let mut ret_len: u32 = 0;
        QueryInformationJobObject(
            h_job,
            JobObjectBasicAccountingInformation,
            &mut acct_info as *mut _ as *mut c_void,
            size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            &mut ret_len,
        );

        let mut limit_stats: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        QueryInformationJobObject(
            h_job,
            JobObjectExtendedLimitInformation,
            &mut limit_stats as *mut _ as *mut c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            &mut ret_len,
        );

        // Nhân Windows đo thời gian CPU theo đơn vị 100 nano-giây (chia 10_000 để ra mili-giây)
        let user_ms = acct_info.TotalUserTime as f64 / 10_000.0;
        let kernel_ms = acct_info.TotalKernelTime as f64 / 10_000.0;
        let peak_ram_mb = limit_stats.PeakJobMemoryUsed as f64 / (1024.0 * 1024.0);

        println!("\n================ BÁO CÁO SANDBOX ================");
        if timed_out {
            println!("Trạng thái   : BỊ DIỆT DO QUÁ TIMEOUT ({} ms)", timeout_ms);
        } else {
            println!("Trạng thái   : Hoàn tất (Exit Code = {})", exit_code);
        }
        println!("Tổng tiến trình đã tạo : {}", acct_info.TotalProcesses);
        println!(
            "RAM đỉnh (Peak Job)    : {:.2} MB / {} MB",
            peak_ram_mb, max_ram_mb
        );
        println!("CPU User-mode đã đốt   : {:.2} ms", user_ms);
        println!("CPU Kernel-mode đã đốt : {:.2} ms", kernel_ms);
        println!("=================================================");

        // --- 2.6. Dọn dẹp toàn bộ Handle ---
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        CloseHandle(h_low_token);
        CloseHandle(h_job);
    }
}

// chi tiết nhân Windows ở Bước 4:
// TerminateJobObject(h_job, 137) khi gặp WAIT_TIMEOUT: Thay vì chỉ giết mỗi tiến trình gốc bằng TerminateProcess, TerminateJobObject quét sạch toàn bộ tiến trình con/cháu đang nằm trong Job với mã thoát 137 (quy ước chuẩn của Docker/Linux khi container bị kill do vượt ngưỡng).

// PeakJobMemoryUsed: Nhân Windows tự ghi nhận mức đỉnh RAM cao nhất mà toàn bộ cây tiến trình từng chạm tới suốt vòng đời chạy — rất hữu ích để chấm điểm hiệu năng hoặc định mức tài nguyên cho tác vụ.

// Tách bạch TotalUserTime vs TotalKernelTime: Windows đếm thời gian CPU theo tick 100 nano-giây và tách riêng thời gian chạy code ứng dụng (Ring 3 — User-mode) với thời gian gọi hàm hệ thống đọc file/mạng (Ring 0 — Kernel-mode).

// Chạy thử & Đóng gói win-sandbox.exe:
// Test bị diệt do Timeout 3 giây:

// PowerShell

// cargo run -- ping -n 10 127.0.0.1
// Đúng 3 giây, sandbox tự ngắt ping và in báo cáo BỊ DIỆT DO QUÁ TIMEOUT (3000 ms).

// Test đo RAM đỉnh & thời gian CPU (chạy script Python cấp phát 35 MB RAM):

// PowerShell

// cargo run -- python -c "a = bytearray(35 * 1024 * 1024); sum(range(2_000_000))"
// Bạn sẽ thấy mục RAM đỉnh (Peak Job) hiện đúng khoảng ~40-45 MB / 64 MB cùng số mili-giây CPU User/Kernel đã tiêu thụ.

// Đóng gói file chạy độc lập:

// PowerShell

// cargo build --release
// Thành phẩm nằm tại target\release\win-sandbox.exe.
