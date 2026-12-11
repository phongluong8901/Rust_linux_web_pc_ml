// // Bước 1: Chụp bảng tiến trình Kernel (ToolHelp32) & Kiểm tra quyền mở bộ nhớ (OpenProcess)

// use std::env; //Nạp module đọc tham số dòng lệnh để lấy từ khóa lọc tên tiến trình (ví dụ
// use std::mem::{size_of, zeroed}; //trả về kích thước (tính bằng byte) của một kiểu dữ liệu; zeroed tạo một struct C/Win32 với toàn bộ byte trong RAM đều bằng 0.
// use windows_sys::Win32::Foundation::{
//     CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HANDLE, INVALID_HANDLE_VALUE,
// };
// //HANDLE: Tay cầm trỏ tới đối tượng nhân Windows.
// //CloseHandle: Đóng handle và trả tài nguyên về cho OS.
// //GetLastError: Lấy mã lỗi gần nhất khi hàm Win32 thất bại.
// //ERROR_ACCESS_DENIED: Hằng số mã lỗi 5 (bị nhân từ chối quyền truy cập).
// //INVALID_HANDLE_VALUE: Hằng số -1 (isize), giá trị lỗi đặc trưng của nhóm hàm ToolHelp32.
// use windows_sys::Win32::System::Diagnostics::ToolHelp::{
//     CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
// };
// //CreateToolhelp32Snapshot: Yêu cầu nhân Windows đóng băng và chụp lại danh sách tiến trình đang chạy.
// //TH32CS_SNAPPROCESS: Cờ chỉ định chỉ chụp danh sách tiến trình (bỏ qua module/heap cho nhẹ).
// //PROCESSENTRY32W: Struct C chứa thông tin 1 tiến trình (PID, PID cha, số luồng, tên file .exe dạng UTF-16).
// //Process32FirstW / Process32NextW: Con trỏ duyệt phần tử đầu tiên và các phần tử tiếp theo trong bản chụp.
// use windows_sys::Win32::System::Threading::{
//     OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
// };
// //OpenProcess: Xin nhân Windows cấp quyền tương tác với một tiến trình khác qua PID
// //PROCESS_QUERY_INFORMATION: Quyền đọc thông tin cơ bản của tiến trình.
// //PROCESS_VM_READ: Quyền đọc trực tiếp vùng bộ nhớ ảo (Virtual Memory) của tiến trình đó.

// //ưu lại 4 thông tin gọn gàng sau khi bóc tách từ struct C thô PROCESSENTRY32W.
// struct ProcInfo {
//     pid: u32,
//     ppid: u32,
//     threads: u32,
//     name: String,
// }

// // =========================================================================
// // KHỐI 1: CHỤP SNAPSHOT TOÀN BỘ TIẾN TRÌNH TỪ NHÂN WINDOWS
// // =========================================================================
// fn list_processes() -> Result<Vec<ProcInfo>, u32> {
//     //Hàm trả về danh sách Vec<ProcInfo> nếu thành công, hoặc mã lỗi Win32 (u32) nếu thất bại.
//     unsafe {
//         // Yêu cầu nhân OS chụp bảng danh sách tiến trình tại thời điểm hiện tại
//         //Gọi xuống nhân Windows chụp bảng tiến trình toàn hệ thống (tham số thứ hai là 0 vì chụp toàn máy, không giới hạn 1 PID cụ thể).
//         let h_snap: HANDLE = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
//         // /Kiểm tra nếu handle trả về là -1 thì lấy mã lỗi hệ thống và thoát hàm ngay.
//         if h_snap == INVALID_HANDLE_VALUE {
//             return Err(GetLastError());
//         }

//         // Bắt buộc điền đúng kích thước struct vào `dwSize` trước khi gọi Process32FirstW
//         let mut entry: PROCESSENTRY32W = zeroed(); //Tạo một biến PROCESSENTRY32W rỗng (0 toàn bộ) để Windows đổ dữ liệu từng tiến trình vào.
//                                                    //Điền kích thước thật của struct vào trường dwSize. Đây là luật bắt buộc của Win32 API: nếu quên dòng này, Process32FirstW sẽ từ chối chạy vì không nhận diện được kích thước bộ đệm.
//         entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

//         //Khởi tạo mảng động rỗng để gom kết quả.
//         let mut list = Vec::new();
//         //Lấy tiến trình đầu tiên trong snapshot; nếu khác 0 (có dữ liệu) thì bước vào vòng lặp duyệt toàn bộ danh sách.
//         if Process32FirstW(h_snap, &mut entry) != 0 {
//             loop {
//                 // Cắt chuỗi tên file UTF-16 tại ký tự kết thúc '\0'
//                 let len = entry //là mảng cố định 260 phần tử kiểu u16 (UTF-16), tên file kết thúc bằng ký tự rỗng 0 (\0). Dòng này tìm vị trí số 0 đầu tiên để cắt bỏ phần rác phía sau.
//                     .szExeFile
//                     .iter()
//                     .position(|&c| c == 0)
//                     .unwrap_or(entry.szExeFile.len());
//                 //Chuyển lát cắt UTF-16 vừa tìm được sang String UTF-8 chuẩn của Rust.
//                 let name = String::from_utf16_lossy(&entry.szExeFile[..len]);

//                 //Đóng gói PID, Parent PID (tiến trình cha đã sinh ra nó), số lượng luồng (cntThreads) và tên file vào mảng list.
//                 list.push(ProcInfo {
//                     pid: entry.th32ProcessID,
//                     ppid: entry.th32ParentProcessID,
//                     threads: entry.cntThreads,
//                     name,
//                 });

//                 // Chuyển sang tiến trình kế tiếp trong snapshot; hết danh sách thì trả về 0
//                 //Dịch con trỏ sang tiến trình kế tiếp trong snapshot. Khi đã duyệt hết danh sách, hàm trả về 0 và vòng loop dừng lại.
//                 if Process32NextW(h_snap, &mut entry) == 0 {
//                     break;
//                 }
//             }
//         }

//         //Giải phóng vùng nhớ snapshot trong nhân Windows rồi trả danh sách ra ngoài.
//         CloseHandle(h_snap);
//         Ok(list)
//     }
// }

// // =========================================================================
// // KHỐI 2: THỬ MỞ HANDLE ĐỌC BỘ NHỚ CỦA TIẾN TRÌNH (OpenProcess)
// // =========================================================================
// //Nhận vào một pid và trả về chuỗi tĩnh mô tả mức độ truy cập RAM của tiến trình đó.
// fn check_memory_access(pid: u32) -> &'static str {
//     if pid == 0 || pid == 4 {
//         //(System Idle Process) và PID 4 (System — nhân NT) là hai tiến trình lõi của kernel, không bao giờ mở được từ User-mode nên loại trừ trước.
//         return "KERNEL (System/Idle)";
//     }
//     unsafe {
//         // Xin quyền truy vấn thông tin + đọc không gian địa chỉ ảo (VM_READ)
//         let h_proc = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
//         if h_proc.is_null() {
//             let err = GetLastError();
//             if err == ERROR_ACCESS_DENIED {
//                 //Mã lỗi 5: tiến trình được nhân bảo vệ (Protected Process Light) hoặc chạy ở quyền cao hơn.
//                 return "KHOA (PPL / Admin)";
//             }
//             return "DA THOAT"; //nghĩa là tiến trình vừa tắt trong tích tắc giữa lúc chụp snapshot và lúc gọi
//         }
//         CloseHandle(h_proc); //Nếu mở thành công, đóng ngay handle để không rò rỉ tài nguyên và báo tiến trình này sẵn sàng cho Bước 2–3 soi RAM.
//         "MO DUOC (VM_READ)"
//     }
// }

// // =========================================================================
// // KHỐI 3: LỌC VÀ HIỂN THỊ BẢNG TIẾN TRÌNH
// // =========================================================================
// fn main() {
//     // Cho phép lọc theo tên (vd: `cargo run -- explorer` hoặc `cargo run -- code`)
//     let filter = env::args().nth(1).map(|s| s.to_lowercase()); //Lấy tham số dòng lệnh đầu tiên sau tên file thực thi (nth(1)), nếu có thì đổi hết sang chữ thường để tìm kiếm không phân biệt hoa/thường.

//     //Gọi hàm chụp danh sách tiến trình; nếu lỗi thì dừng chương trình.
//     let procs = list_processes().expect("Không chụp được snapshot tiến trình");
//     println!("Tổng tiến trình đang chạy trên Windows: {}\n", procs.len());
//     println!(
//         "{:<8} {:<8} {:<8} {:<22} {}",
//         "PID", "PPID", "THREADS", "TRANG THAI RAM", "TEN TIEN TRINH"
//     );
//     println!("{}", "-".repeat(78));

//     let mut shown = 0; //Biến đếm số dòng đã in ra màn hình.
//     for p in &procs {
//         //Nếu người dùng có truyền từ khóa lọc mà tên tiến trình không chứa từ khóa đó thì bỏ qua (continue).
//         if let Some(ref kw) = filter {
//             if !p.name.to_lowercase().contains(kw) {
//                 continue;
//             }
//         }
//         //Thử mở handle kiểm tra quyền đọc RAM của tiến trình này.
//         let status = check_memory_access(p.pid);
//         println!(
//             "{:<8} {:<8} {:<8} {:<22} {}",
//             p.pid, p.ppid, p.threads, status, p.name
//         );
//         shown += 1;
//         // Nếu không truyền từ khóa lọc thì hiển thị 25 tiến trình đầu cho gọn màn hình
//         if filter.is_none() && shown >= 25 {
//             println!("... (Truyền từ khóa để lọc, vd: `cargo run -- powershell`)");
//             break;
//         }
//     }
// }

// // Chạy thử Bước 1:
// // Xem 25 tiến trình đầu:

// // PowerShell

// // cargo run
// // Lọc riêng các tiến trình PowerShell để lấy sẵn một PID chuẩn bị cho Bước 2:

// // PowerShell

// // cargo run -- powershell

// --- Sang Bước 2: Duyệt bản đồ bộ nhớ ảo 64-bit (VirtualQueryEx) của tiến trình mục tiêu.
// Mỗi tiến trình 64-bit trên Windows sở hữu không gian địa chỉ ảo lên tới 128 TB (0x0000000000000000 $\rightarrow$ 0x00007FFFFFFFFFFF). Nhân Windows chia không gian này thành hàng trăm khối liên tiếp gọi là Memory Region. Dùng VirtualQueryEx, ta sẽ nhảy từ khối này sang khối kế tiếp (addr += RegionSize) để vẽ toàn bộ bản đồ RAM của một tiến trình bất kỳ:
// Loại vùng (Type): Phân biệt đâu là file .exe/.dll nạp lên (MEM_IMAGE), đâu là Heap/Stack chứa dữ liệu động (MEM_PRIVATE), và đâu là file ánh xạ bộ nhớ (MEM_MAPPED).

// Quyền bảo vệ trang (Protect): Phân biệt vùng chứa mã máy (RX / RWX) với vùng chứa biến dữ liệu (RW / R).

// use std::env;
// use std::ffi::c_void;
// use std::mem::{size_of, zeroed};
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
// use windows_sys::Win32::System::Memory::{
//     VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_FREE, MEM_IMAGE, MEM_MAPPED,
//     MEM_PRIVATE, MEM_RESERVE, PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
//     PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
//     PAGE_WRITECOPY,
// };
// use windows_sys::Win32::System::Threading::{
//     GetCurrentProcessId, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
// };

// // =========================================================================
// // KHỐI 1: CÁC HÀM DỊCH CỜ BIT CỦA NHÂN WINDOWS SANG CHUỖI DỄ ĐỌC
// // =========================================================================

// // Dịch trạng thái cấp phát của vùng nhớ ảo
// fn format_state(state: u32) -> &'static str {
//     match state {
//         MEM_COMMIT => "COMMIT",   // Đã ánh xạ RAM vật lý / Pagefile thật (đọc được)
//         MEM_RESERVE => "RESERVE", // Mới giữ chỗ địa chỉ ảo, chưa có RAM thật
//         MEM_FREE => "FREE",       // Vùng trống chưa dùng
//         _ => "UNKNOWN",
//     }
// }

// // Dịch nguồn gốc của vùng nhớ
// fn format_type(mem_type: u32) -> &'static str {
//     match mem_type {
//         MEM_IMAGE => "IMAGE (EXE/DLL)", // Code & hằng số của file thực thi / thư viện
//         MEM_PRIVATE => "PRIVATE (Heap)", // Bộ nhớ riêng (Heap, Stack, biến động)
//         MEM_MAPPED => "MAPPED (File)",  // Vùng chia sẻ bộ nhớ hoặc file map
//         _ => "-",
//     }
// }

// // Dịch cờ quyền truy cập trang nhớ (Read / Write / Execute / Guard)
// fn format_protect(protect: u32) -> String {
//     let base = protect & !PAGE_GUARD; // Tách cờ bảo vệ chính ra khỏi cờ PAGE_GUARD
//     let mut s = match base {
//         PAGE_NOACCESS => "---",
//         PAGE_READONLY => "R--",
//         PAGE_READWRITE => "RW-",
//         PAGE_WRITECOPY => "WC-",
//         PAGE_EXECUTE => "--X",
//         PAGE_EXECUTE_READ => "R-X",
//         PAGE_EXECUTE_READWRITE => "RWX", // Vùng vừa ghi vừa thực thi (hay gặp ở JIT / Shellcode)
//         PAGE_EXECUTE_WRITECOPY => "WCX",
//         _ => "???",
//     }
//     .to_string();

//     if (protect & PAGE_GUARD) != 0 {
//         s.push_str("+GUARD"); // Trang bẫy dùng để tự mở rộng Stack khi đầy
//     }
//     s
// }

// // =========================================================================
// // KHỐI 2: DUYỆT TOÀN BỘ KHÔNG GIAN ĐỊA CHỈ ẢO BẰNG VirtualQueryEx
// // =========================================================================
// unsafe fn scan_memory_map(h_proc: HANDLE, show_all: bool) {
//     let mut addr: usize = 0; // Bắt đầu quét từ địa chỉ 0x0
//     let mut mbi: MEMORY_BASIC_INFORMATION = zeroed();
//     let mbi_size = size_of::<MEMORY_BASIC_INFORMATION>();

//     let mut total_commit_bytes: usize = 0;
//     let mut commit_regions: usize = 0;
//     let mut rwx_regions: usize = 0;
//     let mut printed_rows: usize = 0;

//     println!(
//         "{:<18} {:<12} {:<10} {:<16} {}",
//         "DIA CHI NEN (BASE)", "KICH THUOC", "TRANG THAI", "QUYEN TRANG", "LOAI VUNG NHO"
//     );
//     println!("{}", "-".repeat(78));

//     // Nhảy qua từng khối vùng nhớ ảo cho tới khi chạm trần không gian User-mode (128 TB)
//     while VirtualQueryEx(h_proc, addr as *const c_void, &mut mbi, mbi_size) == mbi_size {
//         if mbi.State == MEM_COMMIT {
//             commit_regions += 1;
//             total_commit_bytes += mbi.RegionSize;

//             if (mbi.Protect & PAGE_EXECUTE_READWRITE) != 0 {
//                 rwx_regions += 1;
//             }

//             // Mặc định chỉ in các vùng MEM_COMMIT (có RAM thật); truyền `--all` để in cả FREE/RESERVE
//             if show_all || printed_rows < 35 {
//                 let size_kb = mbi.RegionSize / 1024;
//                 println!(
//                     "0x{:016X} {:>8} KB  {:<10} {:<16} {}",
//                     mbi.BaseAddress as usize,
//                     size_kb,
//                     format_state(mbi.State),
//                     format_protect(mbi.Protect),
//                     format_type(mbi.Type)
//                 );
//                 printed_rows += 1;
//             }
//         } else if show_all {
//             let size_kb = mbi.RegionSize / 1024;
//             println!(
//                 "0x{:016X} {:>8} KB  {:<10} {:<16} {}",
//                 mbi.BaseAddress as usize,
//                 size_kb,
//                 format_state(mbi.State),
//                 "-",
//                 "-"
//             );
//         }

//         // Nhảy tới địa chỉ bắt đầu của vùng kế tiếp (tránh tràn số học)
//         if mbi.RegionSize == 0 {
//             break;
//         }
//         match (mbi.BaseAddress as usize).checked_add(mbi.RegionSize) {
//             Some(next_addr) => addr = next_addr,
//             None => break,
//         }
//     }

//     println!("{}", "=".repeat(78));
//     println!(
//         "[Tong ket] Vung MEM_COMMIT: {} vung | Tong RAM cap phat: {:.2} MB | Vung RWX: {}",
//         commit_regions,
//         total_commit_bytes as f64 / (1024.0 * 1024.0),
//         rwx_regions
//     );
// }

// // =========================================================================
// // KHỐI 3: HÀM CHÍNH — MỞ TIẾN TRÌNH THEO PID VÀ QUÉT BẢN ĐỒ RAM
// // =========================================================================
// fn main() {
//     let args: Vec<String> = env::args().skip(1).collect();
//     let show_all = args.iter().any(|a| a == "--all");

//     // Lấy PID từ tham số dòng lệnh; nếu không truyền thì tự soi chính tiến trình nt-spy
//     let target_pid: u32 = args
//         .iter()
//         .find_map(|a| a.parse::<u32>().ok())
//         .unwrap_or_else(|| unsafe { GetCurrentProcessId() });

//     unsafe {
//         let h_proc = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, target_pid);
//         if h_proc.is_null() {
//             panic!(
//                 "Không mở được PID {} (mã lỗi Win32 = {}). Hãy kiểm tra PID còn chạy hoặc không phải PPL.",
//                 target_pid,
//                 GetLastError()
//             );
//         }

//         println!(
//             "[nt-spy] Đang quét bản đồ bộ nhớ ảo 64-bit của PID = {}\n",
//             target_pid
//         );
//         scan_memory_map(h_proc, show_all);

//         CloseHandle(h_proc);
//     }
// }

// // 3 kiến thức bộ nhớ ảo Windows lộ diện rõ trong bảng output:
// // Chỉ vùng MEM_COMMIT + có quyền đọc (R--, RW-, R-X, RWX) mới gọi được ReadProcessMemory: Nếu bạn đọc nhầm vào vùng MEM_FREE, MEM_RESERVE hoặc trang có cờ PAGE_NOACCESS / +GUARD, nhân Windows sẽ từ chối ngay với lỗi ERROR_PARTIAL_COPY (299). Đây chính là bộ lọc ta dùng ở Bước 3 để quét RAM không bao giờ bị lỗi.

// // Nhận diện cấu trúc tiến trình qua cột LOAI VUNG NHO:

// // Các khối IMAGE (EXE/DLL) thường đi theo cụm: phần đầu là R-- (PE Header), tiếp theo là R-X (mã máy .text), rồi tới RW- (biến toàn cục .data).

// // Các khối PRIVATE (Heap) kích thước lớn (RW-) chính là nơi chứa biến, chuỗi ký tự và object trong RAM của ứng dụng.

// // Vùng RWX (PAGE_EXECUTE_READWRITE): Trong tiến trình PowerShell (chạy trên .NET CLR), bạn sẽ thấy xuất hiện các vùng PRIVATE (Heap) có quyền RWX — đó chính là vùng bộ nhớ cấp phát động để trình biên dịch JIT (Just-In-Time) sinh mã máy x64 trực tiếp lúc chạy.

// // Chạy thử Bước 2:
// // Dùng ngay một trong các PID powershell.exe bạn vừa tìm được ở Bước 1 (ví dụ 23204 hoặc 24496):

// // PowerShell

// // cargo run -- 23204
// // (Nếu muốn xem toàn bộ các vùng kể cả FREE và RESERVE, thêm cờ --all: cargo run -- 23204 --all).

// // 1. Tại sao bắt buộc phải có Bước 2? (Để làm gì?)Trên Windows 64-bit, mỗi tiến trình (như powershell.exe hay một game) được nhân OS cấp cho một không gian địa chỉ ảo khổng lồ lên tới 128 TB (0x0 $\rightarrow$ 0x7FFFFFFFFFFF).Nếu ở Bước 3 bạn muốn làm chức năng giống Cheat Engine (tìm xem biến HP = 100 hoặc chuỗi mật khẩu đang nằm ở đâu trong RAM của tiến trình khác), bạn không thể chạy vòng lặp for addr in 0..128_TB để gọi ReadProcessMemory được vì:99.99% không gian 128 TB đó là khoảng trống không có RAM thật. Gọi hàm đọc vào vùng trống sẽ báo lỗi ngay lập tức và mất hàng năm trời để quét hết.Có những vùng cấm đụng vào (như trang bẫy PAGE_GUARD của Stack) — đọc nhầm vào đó sẽ làm sai lệch cơ chế tự mở rộng bộ nhớ của tiến trình mục tiêu.$\rightarrow$ Vì vậy, Bước 2 dùng VirtualQueryEx để hỏi nhân Windows: "Trong 128 TB của tiến trình này, những khúc địa chỉ nào thực sự đang chứa dữ liệu thật, dài bao nhiêu byte, và có được phép đọc không?" — lọc ra danh sách tọa độ sạch để Bước 3 đọc siêu nhanh (chỉ mất vài mili-giây).
// // 2. Thực tế Bước 2 đang làm gì bên dưới?
// // Thay vì đi từng byte một, hàm scan_memory_map dùng kỹ thuật nhảy cóc theo từng khối (Region):

// // Hỏi thông tin khối hiện tại (VirtualQueryEx):
// // Bắt đầu từ địa chỉ 0x0, nó hỏi nhân Windows: "Khối nhớ bắt đầu từ địa chỉ này có kích thước (RegionSize) bao nhiêu và tính chất gì?"
// // Nhân Windows trả lời qua struct MEMORY_BASIC_INFORMATION: "Khối này dài 64 KB, trạng thái FREE".

// // Nhảy thẳng sang đầu khối tiếp theo (addr = BaseAddress + RegionSize):
// // Biết khối hiện tại dài 64 KB rồi, vòng lặp cộng thẳng 64 KB vào addr để nhảy qua khối kế tiếp. Nhờ vậy, nó duyệt sạch cả 128 TB không gian ảo chỉ trong vài trăm vòng lặp (chưa tới 1 mili-giây).

// // Phân loại "tính chất" của từng khối để phục vụ 3 mục đích thực chiến:

// // Lọc vùng sống (State == MEM_COMMIT): Chỉ giữ lại các khối đã được gắn RAM vật lý thật (bỏ qua FREE là đất trống và RESERVE là đất mới xí chỗ chưa xây).

// // Tìm nơi chứa biến & chuỗi (PRIVATE + RW-): Các khối có nhãn PRIVATE (Heap) và quyền RW- (Đọc + Ghi) chính là nơi ứng dụng lưu biến, chuỗi ký tự, token, dữ liệu người dùng. Đây là mục tiêu chính mà Bước 3 sẽ chọc vào đọc.

// // Săn mã độc / Shellcode (RWX): Bình thường mã chương trình (IMAGE) chỉ có quyền R-X (Đọc + Chạy, không được sửa), còn dữ liệu (PRIVATE) chỉ có quyền RW- (Đọc + Ghi, không được chạy). Nếu phát hiện một vùng PRIVATE mà lại có đủ cả 3 quyền RWX (Vừa ghi vừa chạy mã máy), đó là dấu hiệu của trình biên dịch JIT (.NET/Chrome) hoặc kỹ thuật tiêm mã độc (Process Injection / Shellcode) mà các phần mềm Antivirus/EDR luôn theo dõi sát sao.

// --- Sang Bước 3: Đọc trực tiếp RAM của tiến trình khác (ReadProcessMemory), săn chuỗi UTF-8 / UTF-16LE và xuất Hex Dump.
// Tận dụng bộ lọc vùng nhớ MEM_COMMIT ở Bước 2, chương trình sẽ bỏ qua toàn bộ vùng trống hoặc vùng bẫy (PAGE_GUARD), chỉ đọc các trang RAM thật có quyền đọc, rồi quét đồng thời cả 2 chuẩn mã hóa chuỗi trên Windows:UTF-8 / ASCII: Chuẩn của Rust, Python, C/C++ hiện đại ("ABC" $\rightarrow$ 41 42 43).UTF-16LE (Wide String): Chuẩn mặc định của nhân Windows, .NET và PowerShell ("ABC" $\rightarrow$ 41 00 42 00 43 00).

// use std::env;
// use std::ffi::c_void;
// use std::mem::{size_of, zeroed};
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
// use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
// use windows_sys::Win32::System::Memory::{
//     VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READ,
//     PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY,
//     PAGE_READWRITE, PAGE_WRITECOPY,
// };
// use windows_sys::Win32::System::Threading::{
//     OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
// };

// // =========================================================================
// // KHỐI 1: KIỂM TRA VÙNG NHỚ AN TOÀN ĐỂ ĐỌC & IN HEX DUMP
// // =========================================================================

// // Chỉ cho phép đọc các vùng đã cấp phát RAM thật và không dính cờ cấm/bẫy
// fn is_readable_region(mbi: &MEMORY_BASIC_INFORMATION) -> bool {
//     if mbi.State != MEM_COMMIT {
//         return false;
//     }
//     if (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0 {
//         return false;
//     }
//     let base_protect = mbi.Protect & !PAGE_GUARD;
//     matches!(
//         base_protect,
//         PAGE_READONLY
//             | PAGE_READWRITE
//             | PAGE_WRITECOPY
//             | PAGE_EXECUTE_READ
//             | PAGE_EXECUTE_READWRITE
//             | PAGE_EXECUTE_WRITECOPY
//     )
// }

// // In 48 byte xung quanh vị trí tìm thấy theo chuẩn Hex Dump (Địa chỉ | Hex | ASCII)
// fn print_hex_dump(buf: &[u8], match_offset: usize, base_addr: usize, encoding: &str) {
//     let start = match_offset.saturating_sub(16);
//     let end = (match_offset + 32).min(buf.len());
//     let slice = &buf[start..end];

//     println!(
//         "[TIM THAY - {}] Dia chi ao: 0x{:016X}",
//         encoding,
//         base_addr + match_offset
//     );

//     for (line_idx, chunk) in slice.chunks(16).enumerate() {
//         let line_addr = base_addr + start + line_idx * 16;
//         print!("  0x{:016X}  ", line_addr);

//         // Cột mã Hex (16 byte mỗi dòng)
//         for i in 0..16 {
//             if i < chunk.len() {
//                 print!("{:02X} ", chunk[i]);
//             } else {
//                 print!("   ");
//             }
//             if i == 7 {
//                 print!(" ");
//             }
//         }

//         // Cột ký tự ASCII đọc được
//         print!(" |");
//         for &b in chunk {
//             if b.is_ascii_graphic() || b == b' ' {
//                 print!("{}", b as char);
//             } else {
//                 print!(".");
//             }
//         }
//         println!("|");
//     }
//     println!();
// }

// // =========================================================================
// // KHỐI 2: QUÉT TOÀN BỘ VÙNG RAM HỢP LỆ CỦA TIẾN TRÌNH MỤC TIÊU
// // =========================================================================
// unsafe fn scan_process_memory(h_proc: HANDLE, target_str: &str) {
//     // Chuẩn bị 2 mẫu byte cần tìm: UTF-8 và UTF-16LE
//     let needle_utf8 = target_str.as_bytes();
//     let needle_utf16: Vec<u8> = target_str
//         .encode_utf16()
//         .flat_map(|u| u.to_le_bytes())
//         .collect();

//     let mut addr: usize = 0;
//     let mut mbi: MEMORY_BASIC_INFORMATION = zeroed();
//     let mbi_size = size_of::<MEMORY_BASIC_INFORMATION>();

//     let mut scanned_bytes: usize = 0;
//     let mut total_matches: usize = 0;
//     let max_matches = 15; // Giới hạn 15 kết quả đầu tiên để tránh trôi màn hình

//     while VirtualQueryEx(h_proc, addr as *const c_void, &mut mbi, mbi_size) == mbi_size {
//         if is_readable_region(&mbi) && mbi.RegionSize > 0 {
//             // Giới hạn tối đa 32 MB mỗi lần đọc để tránh cấp phát quá lớn
//             let read_size = mbi.RegionSize.min(32 * 1024 * 1024);
//             let mut buf = vec![0u8; read_size];
//             let mut bytes_read: usize = 0;

//             // Gọi Win32 API đọc trực tiếp RAM của tiến trình khác vào `buf` của ta
//             let ok = ReadProcessMemory(
//                 h_proc,
//                 mbi.BaseAddress,
//                 buf.as_mut_ptr() as *mut c_void,
//                 read_size,
//                 &mut bytes_read,
//             );

//             if ok != 0 && bytes_read > 0 {
//                 let valid_data = &buf[..bytes_read];
//                 scanned_bytes += bytes_read;
//                 let region_base = mbi.BaseAddress as usize;

//                 // 1. Tìm theo chuẩn UTF-8
//                 if !needle_utf8.is_empty() && valid_data.len() >= needle_utf8.len() {
//                     for (offset, window) in valid_data.windows(needle_utf8.len()).enumerate() {
//                         if window == needle_utf8 {
//                             print_hex_dump(valid_data, offset, region_base, "UTF-8");
//                             total_matches += 1;
//                             if total_matches >= max_matches {
//                                 break;
//                             }
//                         }
//                     }
//                 }

//                 // 2. Tìm theo chuẩn UTF-16LE (chuẩn chuỗi của Windows / .NET / PowerShell)
//                 if total_matches < max_matches
//                     && !needle_utf16.is_empty()
//                     && valid_data.len() >= needle_utf16.len()
//                 {
//                     for (offset, window) in valid_data.windows(needle_utf16.len()).enumerate() {
//                         if window == needle_utf16.as_slice() {
//                             print_hex_dump(valid_data, offset, region_base, "UTF-16LE");
//                             total_matches += 1;
//                             if total_matches >= max_matches {
//                                 break;
//                             }
//                         }
//                     }
//                 }
//             }
//         }

//         if total_matches >= max_matches || mbi.RegionSize == 0 {
//             break;
//         }
//         match (mbi.BaseAddress as usize).checked_add(mbi.RegionSize) {
//             Some(next_addr) => addr = next_addr,
//             None => break,
//         }
//     }

//     println!("{}", "=".repeat(78));
//     println!(
//         "[Tong ket] Da quet {:.2} MB RAM that | Tim thay {} ket qua khop chuoi \"{}\"",
//         scanned_bytes as f64 / (1024.0 * 1024.0),
//         total_matches,
//         target_str
//     );
// }

// // =========================================================================
// // KHỐI 3: HÀM CHÍNH — NHẬN <PID> VÀ <CHUỖI TÌM KIẾM> TỪ CLI
// // =========================================================================
// fn main() {
//     let args: Vec<String> = env::args().skip(1).collect();
//     if args.len() < 2 {
//         eprintln!("Cach dung: cargo run -- <PID> <CHUOI_CAN_TIM>");
//         eprintln!("Vi du    : cargo run -- 23204 \"MAT_KHAU_BI_MAT\"");
//         return;
//     }

//     let target_pid: u32 = args[0].parse().expect("PID phai la so nguyen duong");
//     let search_str = &args[1];

//     unsafe {
//         let h_proc = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, target_pid);
//         if h_proc.is_null() {
//             panic!(
//                 "Khong mo duoc PID {} (ma loi Win32 = {}).",
//                 target_pid,
//                 GetLastError()
//             );
//         }

//         println!(
//             "[nt-spy] Dang quet RAM cua PID {} tim chuoi \"{}\" (UTF-8 & UTF-16LE)...\n",
//             target_pid, search_str
//         );
//         scan_process_memory(h_proc, search_str);

//         CloseHandle(h_proc);
//     }
// }

// // 3 chi tiết hệ thống cần nắm ở Bước 3:
// // Ranh giới không gian địa chỉ ảo: Bạn không thể ép trực tiếp địa chỉ 0x000001A4... của tiến trình khác thành con trỏ Rust để đọc, vì mỗi tiến trình có bảng phân trang (Page Table) riêng trong CPU. ReadProcessMemory nhờ nhân Windows ánh xạ tạm các trang vật lý của tiến trình kia sang vùng đệm buf thuộc tiến trình của bạn.

// // Tại sao trên Windows phải quét cả UTF-16LE? Khi bạn gán một biến chuỗi trong PowerShell hoặc ứng dụng Win32, trong Hex Dump bạn sẽ thấy mỗi ký tự ASCII cách nhau bởi một byte 00 (ví dụ M.A.T._.K.H.A.U.). Nếu chỉ tìm byte UTF-8 thông thường sẽ bỏ sót toàn bộ dữ liệu gốc của Windows.

// // Nền tảng của Memory Patching: Khi đã xác định được địa chỉ ảo chính xác (0x000001...) qua ReadProcessMemory, chỉ cần thêm cờ PROCESS_VM_WRITE | PROCESS_VM_OPERATION lúc OpenProcess và gọi WriteProcessMemory vào đúng địa chỉ đó là bạn có thể sửa trực tiếp giá trị biến trong RAM của tiến trình khác (cơ chế cốt lõi của Cheat Engine / Game Trainer).

// // Bài test thực chiến ngay trên máy:
// // Mở một cửa sổ PowerShell thứ hai, gõ 2 lệnh sau để tạo một biến bí mật nằm trong RAM và lấy PID của chính nó:

// // PowerShell
// // $secret = "BI_MAT_TRONG_RAM_2026"
// // $PID
// // Quay lại cửa sổ PowerShell đang chạy Rust, truyền <PID> vừa hiện ra và chuỗi cần săn:

// // PowerShell

// // cargo run -- <PID_VUA_LAY> "BI_MAT_TRONG_RAM_2026"
// // Bạn sẽ thấy nt-spy lục tung hàng chục MB RAM của PowerShell kia chỉ trong tích tắc, lôi ra đúng địa chỉ ảo 64-bit và in Hex Dump (B.I._.M.A.T... dạng UTF-16LE).

// ---Bước 4 (Bước cuối của nt-spy): Mini-Debugger & Soi thanh ghi CPU x64 (WaitForDebugEvent + GetThreadContext)

// Ở bước cuối cùng này, nt-spy sẽ đóng vai trò một Debugger thực thụ (cơ chế lõi của x64dbg và WinDbg):

// Khởi chạy một tiến trình mục tiêu với cờ DEBUG_ONLY_THIS_PROCESS.

// Bước vào vòng lặp sự kiện gỡ lỗi (Debug Event Loop): hễ tiến trình mục tiêu nạp một file .dll, in chuỗi debug, hoặc chạm lệnh ngắt INT 3 (0xCC), nhân Windows sẽ đóng băng toàn bộ luồng của tiến trình đó và báo cho nt-spy xử lý.

// Khi chạm Breakpoint đầu tiên của Windows Loader (ntdll!LdrpDoDebuggerBreak), nt-spy mở luồng đang chạy (OpenThread) và đọc thẳng trạng thái các thanh ghi CPU 64-bit (RIP, RSP, RBP, RAX, RCX, RDX) bằng GetThreadContext, rồi mới ra lệnh cho CPU chạy tiếp (ContinueDebugEvent).

// use std::env;
// use std::mem::{size_of, zeroed};
// use std::ptr::null;
// use windows_sys::Win32::Foundation::{
//     CloseHandle, GetLastError, DBG_CONTINUE, EXCEPTION_BREAKPOINT, HANDLE,
// };
// use windows_sys::Win32::System::Diagnostics::Debug::{
//     ContinueDebugEvent, GetThreadContext, ReadProcessMemory, WaitForDebugEvent, CONTEXT,
//     CREATE_PROCESS_DEBUG_EVENT, DEBUG_EVENT, EXCEPTION_DEBUG_EVENT, EXIT_PROCESS_DEBUG_EVENT,
//     LOAD_DLL_DEBUG_EVENT, OUTPUT_DEBUG_STRING_EVENT,
// };
// use windows_sys::Win32::System::Threading::{
//     CreateProcessW, OpenThread, DEBUG_ONLY_THIS_PROCESS, INFINITE, PROCESS_INFORMATION,
//     STARTUPINFOW, THREAD_GET_CONTEXT,
// };

// // Cờ CONTEXT_FULL cho kiến trúc x86_64 (CONTEXT_AMD64 | CONTROL | INTEGER | FLOATING_POINT)
// const CONTEXT_FULL_X64: u32 = 0x0010_000B;

// // =========================================================================
// // KHỐI 1: ĐỌC & IN TRẠNG THÁI THANH GHI CPU x64 TẠI THỜI ĐIỂM BREAKPOINT
// // =========================================================================
// fn dump_x64_registers(thread_id: u32) {
//     unsafe {
//         let h_thread = OpenThread(THREAD_GET_CONTEXT, 0, thread_id);
//         if h_thread.is_null() {
//             println!(
//                 "  [!] Khong mo duoc Thread {} (loi: {})",
//                 thread_id,
//                 GetLastError()
//             );
//             return;
//         }

//         let mut ctx: CONTEXT = zeroed();
//         ctx.ContextFlags = CONTEXT_FULL_X64;

//         if GetThreadContext(h_thread, &mut ctx) != 0 {
//             println!("  +------------------- THANH GHI CPU (x86_64) -------------------+");
//             println!(
//                 "  | RIP (Con tro lenh) : 0x{:016X}                    |",
//                 ctx.Rip
//             );
//             println!(
//                 "  | RSP (Dinh Stack)   : 0x{:016X}                    |",
//                 ctx.Rsp
//             );
//             println!(
//                 "  | RBP (Day Stack)    : 0x{:016X}                    |",
//                 ctx.Rbp
//             );
//             println!("  | RAX : 0x{:016X}   RBX : 0x{:016X} |", ctx.Rax, ctx.Rbx);
//             println!("  | RCX : 0x{:016X}   RDX : 0x{:016X} |", ctx.Rcx, ctx.Rdx);
//             println!(
//                 "  | EFlags             : 0x{:08X}                            |",
//                 ctx.EFlags
//             );
//             println!("  +--------------------------------------------------------------+");
//         } else {
//             println!("  [!] GetThreadContext loi: {}", GetLastError());
//         }

//         CloseHandle(h_thread);
//     }
// }

// // =========================================================================
// // KHỐI 2: VÒNG LẶP GỠ LỖI NHÂN WINDOWS (DEBUG EVENT LOOP)
// // =========================================================================
// fn run_debug_loop(h_process: HANDLE) {
//     let mut debug_event: DEBUG_EVENT = unsafe { zeroed() };
//     let mut dll_count: usize = 0;
//     let mut bp_count: usize = 0;

//     loop {
//         let ok = unsafe { WaitForDebugEvent(&mut debug_event, INFINITE) };
//         if ok == 0 {
//             break;
//         }

//         let pid = debug_event.dwProcessId;
//         let tid = debug_event.dwThreadId;

//         unsafe {
//             match debug_event.dwDebugEventCode {
//                 CREATE_PROCESS_DEBUG_EVENT => {
//                     let info = debug_event.u.CreateProcessInfo;
//                     println!(
//                         "[EVENT: CREATE_PROCESS] PID = {} | Base = 0x{:016X} | EntryPoint = {:?}",
//                         pid, info.lpBaseOfImage as usize, info.lpStartAddress
//                     );
//                     if !info.hFile.is_null() {
//                         CloseHandle(info.hFile);
//                     }
//                 }

//                 LOAD_DLL_DEBUG_EVENT => {
//                     let info = debug_event.u.LoadDll;
//                     dll_count += 1;
//                     println!(
//                         "[EVENT: LOAD_DLL #{:<2}] Base Address = 0x{:016X}",
//                         dll_count, info.lpBaseOfDll as usize
//                     );
//                     if !info.hFile.is_null() {
//                         CloseHandle(info.hFile);
//                     }
//                 }

//                 EXCEPTION_DEBUG_EVENT => {
//                     let record = debug_event.u.Exception.ExceptionRecord;
//                     let code = record.ExceptionCode;
//                     let addr = record.ExceptionAddress as usize;

//                     if code == EXCEPTION_BREAKPOINT {
//                         bp_count += 1;
//                         println!(
//                             "\n[EVENT: BREAKPOINT #{}] Dung CPU tai dia chi 0x{:016X} (TID = {})",
//                             bp_count, addr, tid
//                         );
//                         dump_x64_registers(tid);
//                         println!();
//                     } else {
//                         println!(
//                             "[EVENT: EXCEPTION] Ma = 0x{:08X} tai 0x{:016X}",
//                             code as u32, addr
//                         );
//                     }
//                 }

//                 OUTPUT_DEBUG_STRING_EVENT => {
//                     let info = debug_event.u.DebugString;
//                     let len = (info.nDebugStringLength as usize).min(256);
//                     if info.fUnicode == 0 && len > 0 {
//                         let mut buf = vec![0u8; len];
//                         let mut read = 0;
//                         if ReadProcessMemory(
//                             h_process,
//                             info.lpDebugStringData as _,
//                             buf.as_mut_ptr() as _,
//                             len,
//                             &mut read,
//                         ) != 0
//                         {
//                             let msg = String::from_utf8_lossy(&buf[..read]);
//                             println!("[EVENT: DEBUG_STRING] {}", msg.trim_end_matches('\0'));
//                         }
//                     }
//                 }

//                 EXIT_PROCESS_DEBUG_EVENT => {
//                     let code = debug_event.u.ExitProcess.dwExitCode;
//                     println!(
//                         "\n[EVENT: EXIT_PROCESS] PID {} ket thuc (Exit Code = {}) | Tong DLL da nap: {}",
//                         pid, code, dll_count
//                     );
//                     ContinueDebugEvent(pid, tid, DBG_CONTINUE);
//                     break;
//                 }

//                 _ => {}
//             }

//             ContinueDebugEvent(pid, tid, DBG_CONTINUE);
//         }
//     }
// }

// // =========================================================================
// // KHỐI 3: HÀM CHÍNH — KHỞI CHẠY TIẾN TRÌNH DƯỚI QUYỀN DEBUGGER
// // =========================================================================
// fn main() {
//     let args: Vec<String> = env::args().skip(1).collect();
//     let cmd_str = if args.is_empty() {
//         "cmd.exe /C echo Xin chao tu Mini-Debugger!".to_string()
//     } else {
//         args.join(" ")
//     };

//     unsafe {
//         let mut si: STARTUPINFOW = zeroed();
//         si.cb = size_of::<STARTUPINFOW>() as u32;
//         let mut pi: PROCESS_INFORMATION = zeroed();
//         let mut cmd_line: Vec<u16> = format!("{}\0", cmd_str).encode_utf16().collect();

//         let ok = CreateProcessW(
//             null(),
//             cmd_line.as_mut_ptr(),
//             null(),
//             null(),
//             0,
//             DEBUG_ONLY_THIS_PROCESS,
//             null(),
//             null(),
//             &si,
//             &mut pi,
//         );
//         if ok == 0 {
//             panic!("CreateProcessW (Debug) loi: {}", GetLastError());
//         }

//         println!(
//             "[nt-spy] Da gan Debugger vao PID = {} ({})\n",
//             pi.dwProcessId, cmd_str
//         );
//         run_debug_loop(pi.hProcess);

//         CloseHandle(pi.hThread);
//         CloseHandle(pi.hProcess);
//     }
// }

// // 3 cơ chế nhân Windows bạn sẽ thấy khi chạy Bước 4:
// // Chuỗi nạp DLL trước khi hàm main() của mục tiêu kịp chạy: Ngay sau CREATE_PROCESS_DEBUG_EVENT, bạn sẽ thấy hàng loạt sự kiện LOAD_DLL lần lượt hiện ra — đó là lúc ntdll.dll nạp kernel32.dll, kernelbase.dll, ucrtbase.dll vào bộ nhớ tiến trình.

// // Breakpoint INT 3 mặc định của Windows Loader: Ngay khi nạp xong các DLL hệ thống, ntdll.dll tự kích hoạt một lệnh ngắt mềm 0xCC (EXCEPTION_BREAKPOINT), dừng CPU lại để Debugger có cơ hội đặt thêm breakpoint hoặc soi thanh ghi trước khi chương trình thật sự bắt đầu.

// // RIP và RSP thật của CPU x64: Giá trị RIP in ra chính là địa chỉ ảo 64-bit của lệnh máy tiếp theo mà CPU chuẩn bị thực thi bên trong ntdll.dll.

// // Chạy thử & Đóng gói nt-spy.exe:
// // Chạy thử mặc định với cmd.exe:

// // PowerShell

// // cargo run
// // Thử gắn Debugger soi một chương trình khác (ví dụ whoami.exe hoặc python.exe):

// // PowerShell

// // cargo run -- python -c "print('Debugged by Rust!')"
// // Đóng gói file chạy độc lập:

// // PowerShell

// // cargo build --release

// ---Bước 5 (Bước cuối hoàn thiện nt-spy): Ghi đè trực tiếp RAM tiến trình khác (WriteProcessMemory) và đặt Software Breakpoint (0xCC / INT 3) tại Entry Point.
// Ở 4 bước trước, nt-spy mới chỉ dừng ở mức đọc và quan sát thụ động. Sang Bước 5, công cụ này trở thành một Active Patcher & Debugger thực thụ với 3 chế độ lệnh (scan, patch, bp):

// scan: Quét RAM tìm tọa độ chuỗi UTF-8 / UTF-16LE (giữ lại từ Bước 3 để lấy nhanh địa chỉ).

// patch: Mở quyền trang nhớ bằng VirtualProtectEx và ghi đè trực tiếp byte mới vào RAM của tiến trình khác bằng WriteProcessMemory.

// bp (Software Breakpoint): Khi tiến trình mục tiêu vừa nạp vào nhân OS (CREATE_PROCESS_DEBUG_EVENT), nt-spy đọc 1 byte mã máy gốc tại địa chỉ Entry Point (lpStartAddress), ghi đè bằng lệnh ngắt 0xCC (INT 3), xóa cache lệnh CPU (FlushInstructionCache). Khi CPU chạy tới Entry Point và bị đóng băng, nt-spy in toàn bộ thanh ghi, trả lại byte gốc, lùi con trỏ lệnh RIP -= 1 qua SetThreadContext rồi thả cho tiến trình chạy tiếp.

use std::env;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, DBG_CONTINUE, EXCEPTION_BREAKPOINT, HANDLE,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    ContinueDebugEvent, FlushInstructionCache, GetThreadContext, ReadProcessMemory,
    SetThreadContext, WaitForDebugEvent, WriteProcessMemory, CONTEXT, CREATE_PROCESS_DEBUG_EVENT,
    DEBUG_EVENT, EXCEPTION_DEBUG_EVENT, EXIT_PROCESS_DEBUG_EVENT, LOAD_DLL_DEBUG_EVENT,
};
use windows_sys::Win32::System::Memory::{
    VirtualProtectEx, VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READ,
    PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY,
    PAGE_READWRITE, PAGE_WRITECOPY,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, OpenProcess, OpenThread, DEBUG_ONLY_THIS_PROCESS, INFINITE,
    PROCESS_INFORMATION, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
    PROCESS_VM_WRITE, STARTUPINFOW, THREAD_GET_CONTEXT, THREAD_SET_CONTEXT,
};

const CONTEXT_FULL_X64: u32 = 0x0010_000B;

// =========================================================================
// KHỐI 1: HÀM PHỤ TRỢ ĐỌC / GHI BỘ NHỚ AN TOÀN QUA RÀO CẢN PHÂN TRANG
// =========================================================================

// Ghi đè mảng byte vào địa chỉ bất kỳ (tự động mở quyền PAGE_EXECUTE_READWRITE nếu cần)
fn patch_memory_bytes(h_proc: HANDLE, addr: usize, data: &[u8]) -> Result<(), u32> {
    unsafe {
        let mut old_protect: u32 = 0;
        let ptr = addr as *const c_void;

        // 1. Xin nhân Windows đổi tạm quyền trang nhớ sang RWX để ghi được cả vào vùng code (.text)
        if VirtualProtectEx(
            h_proc,
            ptr,
            data.len(),
            PAGE_EXECUTE_READWRITE,
            &mut old_protect,
        ) == 0
        {
            return Err(GetLastError());
        }

        // 2. Ghi trực tiếp mảng byte từ tiến trình hiện tại sang tiến trình mục tiêu
        let mut written: usize = 0;
        let ok_write = WriteProcessMemory(
            h_proc,
            ptr,
            data.as_ptr() as *const c_void,
            data.len(),
            &mut written,
        );
        let write_err = GetLastError();

        // 3. Xóa bộ nhớ đệm lệnh (Instruction Cache) để CPU nạp byte mới thay vì dùng bản cũ
        FlushInstructionCache(h_proc, ptr, data.len());

        // 4. Trả lại quyền bảo vệ trang nhớ ban đầu cho tiến trình mục tiêu
        let mut dummy: u32 = 0;
        VirtualProtectEx(h_proc, ptr, data.len(), old_protect, &mut dummy);

        if ok_write == 0 || written != data.len() {
            return Err(write_err);
        }
        Ok(())
    }
}

fn read_memory_bytes(h_proc: HANDLE, addr: usize, len: usize) -> Result<Vec<u8>, u32> {
    unsafe {
        let mut buf = vec![0u8; len];
        let mut read: usize = 0;
        if ReadProcessMemory(
            h_proc,
            addr as *const c_void,
            buf.as_mut_ptr() as *mut c_void,
            len,
            &mut read,
        ) == 0
        {
            return Err(GetLastError());
        }
        buf.truncate(read);
        Ok(buf)
    }
}

// =========================================================================
// KHỐI 2: CHẾ ĐỘ `scan` — TÌM ĐỊA CHỈ CHUỖI TRONG RAM
// =========================================================================
fn cmd_scan(pid: u32, target_str: &str) {
    let needle_utf8 = target_str.as_bytes();
    let needle_utf16: Vec<u8> = target_str
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();

    unsafe {
        let h_proc = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
        if h_proc.is_null() {
            panic!("Khong mo duoc PID {} (loi: {})", pid, GetLastError());
        }

        let mut addr: usize = 0;
        let mut mbi: MEMORY_BASIC_INFORMATION = zeroed();
        let mbi_size = size_of::<MEMORY_BASIC_INFORMATION>();
        let mut found = 0;

        while VirtualQueryEx(h_proc, addr as *const c_void, &mut mbi, mbi_size) == mbi_size {
            let base_prot = mbi.Protect & !PAGE_GUARD;
            let readable = mbi.State == MEM_COMMIT
                && (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) == 0
                && matches!(
                    base_prot,
                    PAGE_READONLY
                        | PAGE_READWRITE
                        | PAGE_WRITECOPY
                        | PAGE_EXECUTE_READ
                        | PAGE_EXECUTE_READWRITE
                        | PAGE_EXECUTE_WRITECOPY
                );

            if readable && mbi.RegionSize > 0 {
                let read_len = mbi.RegionSize.min(32 * 1024 * 1024);
                if let Ok(buf) = read_memory_bytes(h_proc, mbi.BaseAddress as usize, read_len) {
                    let base = mbi.BaseAddress as usize;
                    if !needle_utf8.is_empty() && buf.len() >= needle_utf8.len() {
                        for (off, win) in buf.windows(needle_utf8.len()).enumerate() {
                            if win == needle_utf8 {
                                println!("[UTF-8]    0x{:016X} -> \"{}\"", base + off, target_str);
                                found += 1;
                            }
                        }
                    }
                    if !needle_utf16.is_empty() && buf.len() >= needle_utf16.len() {
                        for (off, win) in buf.windows(needle_utf16.len()).enumerate() {
                            if win == needle_utf16.as_slice() {
                                println!("[UTF-16LE] 0x{:016X} -> \"{}\"", base + off, target_str);
                                found += 1;
                            }
                        }
                    }
                }
            }

            if mbi.RegionSize == 0 || found >= 15 {
                break;
            }
            match (mbi.BaseAddress as usize).checked_add(mbi.RegionSize) {
                Some(next) => addr = next,
                None => break,
            }
        }

        println!("\n[scan] Tim thay {} dia chi khop.", found);
        CloseHandle(h_proc);
    }
}

// =========================================================================
// KHỐI 3: CHẾ ĐỘ `patch` — GHI ĐÈ DỮ LIỆU TRỰC TIẾP VÀO RAM TIẾN TRÌNH KHÁC
// =========================================================================
fn cmd_patch(pid: u32, addr: usize, new_text: &str, as_utf16: bool) {
    let payload: Vec<u8> = if as_utf16 {
        new_text
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect()
    } else {
        new_text.as_bytes().to_vec()
    };

    unsafe {
        let access = PROCESS_VM_READ | PROCESS_VM_WRITE | PROCESS_VM_OPERATION;
        let h_proc = OpenProcess(access, 0, pid);
        if h_proc.is_null() {
            panic!(
                "Khong mo duoc PID {} voi quyen VM_WRITE (loi: {})",
                pid,
                GetLastError()
            );
        }

        let before = read_memory_bytes(h_proc, addr, payload.len()).unwrap_or_default();
        println!("[TRUOC PATCH] 0x{:016X}: {:02X?}", addr, before);

        patch_memory_bytes(h_proc, addr, &payload).expect("WriteProcessMemory that bai");

        let after = read_memory_bytes(h_proc, addr, payload.len()).unwrap_or_default();
        println!("[SAU PATCH]   0x{:016X}: {:02X?}", addr, after);
        println!(
            "[OK] Da ghi de {} bytes vao RAM cua PID {}!",
            payload.len(),
            pid
        );

        CloseHandle(h_proc);
    }
}

// =========================================================================
// KHỐI 4: CHẾ ĐỘ `bp` — ĐẶT SOFTWARE BREAKPOINT (0xCC) TẠI ENTRY POINT
// =========================================================================
fn dump_registers(tid: u32) -> Option<CONTEXT> {
    unsafe {
        let h_thread = OpenThread(THREAD_GET_CONTEXT, 0, tid);
        if h_thread.is_null() {
            return None;
        }
        let mut ctx: CONTEXT = zeroed();
        ctx.ContextFlags = CONTEXT_FULL_X64;
        let ok = GetThreadContext(h_thread, &mut ctx);
        CloseHandle(h_thread);
        if ok != 0 {
            println!("  +------------------- THANH GHI CPU (x86_64) -------------------+");
            println!(
                "  | RIP (Con tro lenh) : 0x{:016X}                    |",
                ctx.Rip
            );
            println!(
                "  | RSP (Dinh Stack)   : 0x{:016X}                    |",
                ctx.Rsp
            );
            println!("  | RAX : 0x{:016X}   RCX : 0x{:016X} |", ctx.Rax, ctx.Rcx);
            println!("  +--------------------------------------------------------------+");
            Some(ctx)
        } else {
            None
        }
    }
}

fn rewind_rip_by_one(tid: u32) {
    unsafe {
        let h_thread = OpenThread(THREAD_GET_CONTEXT | THREAD_SET_CONTEXT, 0, tid);
        if h_thread.is_null() {
            return;
        }
        let mut ctx: CONTEXT = zeroed();
        ctx.ContextFlags = CONTEXT_FULL_X64;
        if GetThreadContext(h_thread, &mut ctx) != 0 {
            // Sau khi lệnh INT 3 (0xCC - dài 1 byte) nổ, RIP trỏ sang byte kế tiếp.
            // Bắt buộc lùi RIP về đúng địa chỉ gốc trước khi phục hồi byte mã máy!
            ctx.Rip -= 1;
            SetThreadContext(h_thread, &ctx);
        }
        CloseHandle(h_thread);
    }
}

fn cmd_breakpoint_debug(cmd_str: &str) {
    unsafe {
        let mut si: STARTUPINFOW = zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = zeroed();
        let mut cmd_line: Vec<u16> = format!("{}\0", cmd_str).encode_utf16().collect();

        if CreateProcessW(
            null(),
            cmd_line.as_mut_ptr(),
            null(),
            null(),
            0,
            DEBUG_ONLY_THIS_PROCESS,
            null(),
            null(),
            &si,
            &mut pi,
        ) == 0
        {
            panic!("CreateProcessW (Debug) loi: {}", GetLastError());
        }

        let mut debug_event: DEBUG_EVENT = zeroed();
        let mut entry_addr: usize = 0;
        let mut saved_orig_byte: u8 = 0;
        let mut custom_bp_armed = false;
        let mut custom_bp_hit = false;

        loop {
            if WaitForDebugEvent(&mut debug_event, INFINITE) == 0 {
                break;
            }
            let pid = debug_event.dwProcessId;
            let tid = debug_event.dwThreadId;

            match debug_event.dwDebugEventCode {
                CREATE_PROCESS_DEBUG_EVENT => {
                    let info = debug_event.u.CreateProcessInfo;
                    entry_addr = info.lpStartAddress.map(|f| f as usize).unwrap_or(0);
                    if !info.hFile.is_null() {
                        CloseHandle(info.hFile);
                    }

                    // Đọc byte gốc tại Entry Point của file .exe rồi tiêm lệnh INT 3 (0xCC)
                    if entry_addr != 0 {
                        if let Ok(orig) = read_memory_bytes(pi.hProcess, entry_addr, 1) {
                            saved_orig_byte = orig[0];
                            if patch_memory_bytes(pi.hProcess, entry_addr, &[0xCC]).is_ok() {
                                custom_bp_armed = true;
                                println!(
                                    "[ARMED] Da tiem Software Breakpoint (0xCC) tai EntryPoint 0x{:016X} (byte goc = 0x{:02X})",
                                    entry_addr, saved_orig_byte
                                );
                            }
                        }
                    }
                }

                LOAD_DLL_DEBUG_EVENT => {
                    let info = debug_event.u.LoadDll;
                    if !info.hFile.is_null() {
                        CloseHandle(info.hFile);
                    }
                }

                EXCEPTION_DEBUG_EVENT => {
                    let rec = debug_event.u.Exception.ExceptionRecord;
                    let addr = rec.ExceptionAddress as usize;

                    if rec.ExceptionCode == EXCEPTION_BREAKPOINT {
                        if custom_bp_armed && !custom_bp_hit && addr == entry_addr {
                            println!(
                                "\n[HIT CUSTOM BREAKPOINT!] CPU dung dung tai EntryPoint 0x{:016X} (TID = {})",
                                addr, tid
                            );
                            dump_registers(tid);

                            // Phục hồi byte mã máy gốc và lùi RIP -= 1 để chương trình chạy tiếp bình thường
                            patch_memory_bytes(pi.hProcess, entry_addr, &[saved_orig_byte])
                                .expect("Loi phuc hoi byte goc");
                            rewind_rip_by_one(tid);
                            custom_bp_hit = true;
                            println!(
                                "[RESTORED] Da tra byte 0x{:02X} ve 0x{:016X} va lui RIP -= 1. Cho chay tiep...\n",
                                saved_orig_byte, entry_addr
                            );
                        } else {
                            println!(
                                "[SYSTEM BREAKPOINT] Windows Loader (ntdll) dung tai 0x{:016X}",
                                addr
                            );
                        }
                    }
                }

                EXIT_PROCESS_DEBUG_EVENT => {
                    let code = debug_event.u.ExitProcess.dwExitCode;
                    println!("\n[EXIT] Tien trinh ket thuc (Exit Code = {})", code);
                    ContinueDebugEvent(pid, tid, DBG_CONTINUE);
                    break;
                }

                _ => {}
            }

            ContinueDebugEvent(pid, tid, DBG_CONTINUE);
        }

        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
}

// =========================================================================
// KHỐI 5: ĐIỀU PHỐI THAM SỐ CLI
// =========================================================================
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        println!("Cach dung nt-spy:");
        println!("  1. Quet RAM   : cargo run -- scan <PID> <CHUOI>");
        println!("  2. Ghi de RAM : cargo run -- patch <PID> <DIA_CHI_HEX> <CHUOI_MOI> [--utf16]");
        println!("  3. Breakpoint : cargo run -- bp <LENH_CHAY>");
        return;
    }

    match args[0].as_str() {
        "scan" if args.len() >= 3 => {
            let pid: u32 = args[1].parse().expect("PID khong hop le");
            cmd_scan(pid, &args[2]);
        }
        "patch" if args.len() >= 4 => {
            let pid: u32 = args[1].parse().expect("PID khong hop le");
            let hex = args[2].trim_start_matches("0x").trim_start_matches("0X");
            let addr = usize::from_str_radix(hex, 16).expect("Dia chi Hex khong hop le");
            let as_utf16 = args.iter().any(|a| a == "--utf16");
            cmd_patch(pid, addr, &args[3], as_utf16);
        }
        "bp" if args.len() >= 2 => {
            let cmd = args[1..].join(" ");
            cmd_breakpoint_debug(&cmd);
        }
        _ => eprintln!("Tham so khong hop le. Chay `cargo run` khong tham so de xem huong dan."),
    }
}

// 2 bài test thực chiến để hoàn tất nt-spy:
// Test 1: Đặt Software Breakpoint 0xCC chặn đứng CPU tại Entry Point
// Chạy ngay lệnh sau:

// PowerShell

// cargo run -- bp cmd.exe /C echo Da vuot qua Breakpoint!
// Quan sát thứ tự sự kiện diễn ra trong nhân Windows:

// [ARMED]: nt-spy tiêm 0xCC vào địa chỉ EntryPoint của cmd.exe.

// [SYSTEM BREAKPOINT]: Điểm dừng khởi tạo mặc định của ntdll.dll.

// [HIT CUSTOM BREAKPOINT!]: CPU chạm đúng địa chỉ EntryPoint của cmd.exe (chú ý thanh ghi RIP lúc nổ sẽ bằng EntryPoint + 1), sau đó nt-spy trả byte gốc, lùi RIP -= 1 và cmd.exe in ra "Da vuot qua Breakpoint!" rồi thoát sạch với Exit Code = 0.

// Test 2: Sửa biến trong RAM của tiến trình PowerShell khác (scan + patch)
// Ở cửa sổ PowerShell thứ hai, tạo biến và lấy PID:

// PowerShell

// $secret = "BI_MAT_TRONG_RAM_2026"
// $PID
// Ở cửa sổ Rust, tìm địa chỉ [UTF-16LE] của chuỗi đó:

// PowerShell

// cargo run -- scan <PID> "BI_MAT_TRONG_RAM_2026"
// Chọn một địa chỉ [UTF-16LE] ở vùng Heap (ví dụ địa chỉ không nằm trong lịch sử lệnh) và ghi đè bằng chuỗi mới có độ dài bằng nhau (21 ký tự) kèm cờ --utf16:

// PowerShell

// cargo run -- patch <PID> <DIA_CHI_HEX> "DA_BI_SUA_TRONG_RAM!!" --utf16
// Quay lại cửa sổ PowerShell thứ hai, gõ $secret — giá trị biến trong RAM đã đổi ngay lập tức mà tiến trình đó không hề hay biết.

// Đóng gói bản Release cuối cùng của nt-spy:

// PowerShell

// cargo build --release
