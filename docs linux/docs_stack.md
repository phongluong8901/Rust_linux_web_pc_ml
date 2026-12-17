# --- TTL
1. TTL (Time To Live - Thời gian sống)
TTL là một con số quy định giới hạn tồn tại của một gói tin hoặc một dữ liệu trước khi nó bị hủy bỏ hoặc phải tải lại mới. Trong Internet, TTL xuất hiện ở 2 ngữ cảnh phổ biến nhất:

Trong gói tin IP (Tầng mạng - Layer 3):

TTL không tính bằng giây mà tính bằng số bước nhảy (hops) - tức số lượng Router tối đa mà gói tin được phép đi qua.

Mỗi khi gói tin đi qua 1 Router, giá trị TTL sẽ giảm đi 1. Nếu TTL về 0 mà chưa tới đích, Router sẽ hủy gói tin và báo lỗi ngược lại (ICMP Time Exceeded).

Mục đích: Ngăn chặn tình trạng gói tin bị kẹt trong vòng lặp vô hạn (Routing Loop) làm nghẽn mạng. Đây cũng chính là cơ chế để lệnh traceroute / tracert dò đường đi của gói tin (gửi lần lượt các gói có TTL = 1, 2, 3...).

Mặc định phổ biến: Linux thường đặt TTL = 64, Windows đặt TTL = 128.

Trong DNS và Caching (Cloudflare, Redis, Trình duyệt):

TTL tính bằng giây, quy định khoảng thời gian dữ liệu được phép lưu trong bộ nhớ đệm (cache) trước khi hết hạn.

Ví dụ: Bạn trỏ tên miền về IP con Orange Pi với DNS TTL = 300 (5 phút). Các máy chủ DNS trung gian sẽ lưu IP này trong 5 phút; nếu bạn đổi IP mới, phải đợi tối đa 5 phút để toàn bộ người dùng cập nhật được IP mới.

# --- TLS
2. TLS (Transport Layer Security - Bảo mật tầng vận chuyển)
TLS là giao thức mật mã giúp bảo vệ đường truyền dữ liệu giữa Client và Server trên Internet. Nó là phiên bản nâng cấp và thay thế hoàn toàn cho SSL cũ (tuy nhiên thực tế mọi người vẫn hay quen miệng gọi là "chứng chỉ SSL").

Chữ "S" trong HTTPS chính là HTTP chạy bọc bên trong TLS.

3 nhiệm vụ cốt lõi của TLS
Mã hóa (Encryption): Biến dữ liệu thành chuỗi ký tự vô nghĩa khi đi qua mạng. Nhà mạng, chủ quán Wi-Fi hay hacker nghe lén giữa đường không thể đọc được nội dung (mật khẩu, token, tin nhắn).

Xác thực (Authentication): Dùng Chứng chỉ số (TLS Certificate) do các tổ chức uy tín (CA như Let's Encrypt, DigiCert) cấp để chứng minh server bạn đang kết nối đúng là server thật, không phải kẻ giả mạo (chống tấn công Man-in-the-Middle).

Toàn vẹn dữ liệu (Integrity): Đảm bảo gói tin không bị ai sửa đổi hoặc chèn mã độc trên đường truyền.

Cơ chế hoạt động ngắn gọn (TLS Handshake)
Bước 1 (Bắt tay - Mã hóa bất đối xứng): Client và Server xác thực chứng chỉ và dùng thuật toán bất đối xứng (như ECDHE) để cùng thỏa thuận ra một khóa bí mật dùng chung (Session Key) mà không cần gửi trực tiếp khóa đó qua mạng.

Bước 2 (Truyền dữ liệu - Mã hóa đối xứng): Sau khi có khóa chung, hai bên chuyển sang dùng thuật toán đối xứng (như AES-GCM hoặc ChaCha20) để mã hóa toàn bộ dữ liệu trao đổi vì tốc độ xử lý nhanh hơn rất nhiều.

Hiện tại, chuẩn phổ biến và nhanh nhất là TLS 1.3 (chỉ mất 1 vòng bắt tay 1-RTT để thiết lập kết nối).

# --- NAT
Để hiểu tận gốc NAT, cần nhìn xuống tận tầng gói tin (Packet) xem Router thực sự đã "phẫu thuật" dữ liệu như thế nào, cách các loại NAT phân loại mức độ khó tính, và cách các ứng dụng P2P (như WebRTC, game, Remote Desktop) "đục lỗ" xuyên qua nó.

1. Bên trong gói tin: Router thực sự làm gì?
NAT hoạt động tại ranh giới giữa Layer 3 (IP) và Layer 4 (TCP/UDP). Khi một gói tin từ máy trong mạng LAN đi qua Router để ra Internet, Router không chỉ chuyển tiếp mà còn sửa trực tiếp phần Header của gói tin:

Ghi đè IP Header: Thay Source IP (ví dụ 192.168.1.10) bằng Public IP của Router (ví dụ 14.161.2.3).

Ghi đè TCP/UDP Header: Thay Source Port (ví dụ 54321) bằng một port trống trên Router (ví dụ 40001).

Tính lại Checksum: Vì nội dung Header đã bị thay đổi, Router bắt buộc phải tính toán lại IP Header Checksum và TCP/UDP Checksum. Nếu không tính lại, máy chủ đích nhận được sẽ tưởng gói tin bị lỗi đường truyền và vứt bỏ ngay lập tức.

Lưu trạng thái (Stateful Tracking): Router lưu cặp ánh xạ vào bảng NAT Table kèm theo một bộ đếm thời gian (Timeout). Nếu quá thời gian (thường 30-120 giây với UDP, lâu hơn với TCP) mà không có gói tin nào đi qua, Router sẽ xóa dòng đó để giải phóng port.

3. NAT Traversal: Cách vượt NAT để kết nối P2P trực tiếp
Làm sao 2 máy tính (Máy A và Máy B) đều nằm sau 2 cục Router NAT ở hai nhà khác nhau có thể gọi video WebRTC hoặc truyền file trực tiếp mà không cần mở Port Forwarding? Kỹ thuật này gọi là NAT Traversal (bộ giao thức ICE), kết hợp 3 mảnh ghép:

STUN (Session Traversal Utilities for NAT):

Máy A và B cùng gửi một gói tin UDP nhỏ lên một STUN Server (nằm ngoài Internet, rất nhẹ và thường miễn phí, như stun.l.google.com:19302).

STUN Server nhìn vào gói tin đến và trả lời ngược lại: "Tôi thấy IP Public và Port của bạn đang là 14.161.2.3:40001".

Hai máy trao đổi địa chỉ này cho nhau thông qua một kênh trung gian (Signaling Server như WebSocket).

UDP Hole Punching (Đục lỗ NAT):

Máy A gửi một gói tin UDP tới Pub_IP:Port của Máy B. Gói tin này sẽ bị Router của B chặn lại (vì B chưa từng gửi gì cho A), nhưng nó đã kịp mở một dòng trên NAT Table của Router A cho phép nhận phản hồi từ B.

Gần như đồng thời, Máy B cũng gửi gói tin UDP tới Pub_IP:Port của Máy A. Lần này gói tin đi qua được Router A (vì A vừa mở lỗ sẵn) và đồng thời mở luôn lỗ trên Router B.

Từ giây phút đó, hai máy nói chuyện trực tiếp P2P với nhau, không cần qua server trung gian nữa.

TURN (Traversal Using Relays around NAT):

Khi cả hai bên (hoặc một bên) dính Symmetric NAT hoặc tường lửa doanh nghiệp chặn UDP, kỹ thuật đục lỗ thất bại.

Lúc này hệ thống buộc phải dùng phương án dự phòng cuối cùng: TURN Server. Toàn bộ dữ liệu sẽ đi vòng qua TURN Server (giống như một trạm chuyển tiếp). Nhược điểm là tăng độ trễ và tốn băng thông cho chủ server.

4. Hai khái niệm thực chiến hay gặp khácNAT Hairpinning (NAT Loopback): Xảy ra khi bạn tự host server ở nhà (ví dụ myserver.com trỏ về IP Public của nhà bạn) và dùng chính điện thoại đang bắt Wi-Fi ở nhà truy cập vào tên miền đó. Gói tin đi ra tới Router, thấy IP đích là chính mình liền phải "quay đầu xe" (hairpin) đẩy ngược lại vào máy chủ trong LAN. Nhiều Router giá rẻ của nhà mạng không hỗ trợ NAT Hairpinning, dẫn đến lỗi: ra quán cà phê (dùng 4G) thì vào web nhà mình bình thường, nhưng về nhà bắt Wi-Fi lại không vào được.IPv6 có khai tử NAT không? Về mặt lý thuyết là có, vì IPv6 có tới $2^{128}$ địa chỉ, đủ cấp IP Public riêng cho từng bóng đèn, cảm biến hay máy tính trên Trái Đất mà không cần dùng chung IP nữa. Tuy nhiên, việc bỏ NAT không có nghĩa là bỏ bảo mật: các Router IPv6 vẫn giữ lại cơ chế Stateful Firewall (mặc định chặn mọi kết nối từ Internet gọi vào, chỉ cho phép chiều đi ra và phản hồi của nó) để bảo vệ thiết bị nội bộ.

# --- DNS
DNS (Domain Name System) là hệ thống phân giải tên miền phân tán của Internet, làm nhiệm vụ dịch các tên miền dễ nhớ với con người (như google.com) sang địa chỉ IP mà máy tính dùng để định tuyến (như 142.250.190.46).

Về mặt giao thức, DNS chạy chủ yếu trên UDP port 53 để tối ưu tốc độ (không cần bắt tay 3 bước như TCP). Nó chỉ chuyển sang TCP port 53 khi kích thước gói tin phản hồi vượt quá 512 bytes (trừ khi có mở rộng EDNS0) hoặc khi các máy chủ DNS đồng bộ dữ liệu với nhau (Zone Transfer).

1. Luồng phân giải tên miền (DNS Resolution)
Khi bạn gõ một tên miền vào trình duyệt (ví dụ vhostdns.net như trong sơ đồ trên), hệ thống không đi hỏi Internet ngay lập tức mà kiểm tra bộ nhớ đệm (Cache) theo thứ tự: Trình duyệt -> Hệ điều hành (file hosts & OS cache) -> Router.

Nếu tất cả đều chưa có (Cache Miss), quá trình truy vấn 8 bước mới bắt đầu thông qua 4 loại máy chủ phân cấp:

Recursive Resolver (Public DNS như 8.8.8.8 của Google, 1.1.1.1 của Cloudflare, hoặc DNS của nhà mạng): Máy tính gửi yêu cầu tới đây (Bước 1). Thay vì bắt máy bạn tự đi hỏi từng nơi, Resolver sẽ làm "người đi tìm" thay cho bạn.

Root DNS Server (Máy chủ gốc): Resolver hỏi Root Server (Bước 2). Root Server không biết IP của trang web, nhưng nó biết máy chủ nào quản lý đuôi .net và trả về địa chỉ của TLD Server đó (Bước 3). Toàn thế giới chỉ có 13 cụm Root Server (từ A đến M) được nhân bản khắp toàn cầu qua kỹ thuật Anycast.

TLD Server (Top-Level Domain - .com, .net, .vn...): Resolver hỏi tiếp .NET DNS Server (Bước 4). TLD Server trả về địa chỉ của máy chủ quản lý trực tiếp tên miền đó (Bước 5).

Authoritative DNS Server (Máy chủ thẩm quyền): Đây là nơi lưu trữ bản ghi gốc của tên miền (ví dụ bạn cấu hình trên Cloudflare DNS). Resolver hỏi tới đây (Bước 6), nhận về địa chỉ IP chính xác (Bước 7), lưu vào Cache theo thời gian TTL, rồi trả kết quả cuối cùng về cho máy bạn (Bước 8).

3. Lỗ hổng của DNS truyền thống và các chuẩn bảo mật mới
DNS truyền thống (UDP 53) gửi toàn bộ yêu cầu dưới dạng văn bản thuần (plaintext). Điều này dẫn đến 2 rủi ro lớn: nhà mạng hoặc người đứng giữa (MitM) có thể thấy rõ mọi trang web bạn truy cập, và họ có thể chèn phản hồi giả (DNS Spoofing / Hijacking) để chặn web hoặc chuyển hướng bạn sang trang lừa đảo.

Để khắc phục, các chuẩn bảo mật hiện đại đã ra đời:

DoT (DNS over TLS): Bọc truy vấn DNS bên trong lớp mã hóa TLS, chạy trên TCP port 853.

DoH (DNS over HTTPS): Ngụy trang truy vấn DNS thành các gói tin HTTPS thông thường trên port 443. Cách này rất khó bị tường lửa chặn vì trông nó giống hệt lưu lượng lướt web bình thường.

DNSSEC (DNS Security Extensions): Không mã hóa nội dung truy vấn, nhưng dùng chữ ký số mật mã để xác thực bản ghi DNS. Nó đảm bảo rằng địa chỉ IP bạn nhận được đúng là từ Authoritative Server thật sự, chưa bị ai sửa đổi giữa đường.

# --- RTP
1. RTP (Real-time Transport Protocol) — "Xe tải chở dữ liệu"
RTP là giao thức tầng ứng dụng chịu trách nhiệm đóng gói và vận chuyển thực sự các khung hình video và mẫu âm thanh qua mạng.

Chạy trên UDP: Khác với TCP (mất gói là dừng lại chờ gửi lại gây giật lag), RTP ưu tiên chạy trên UDP. Nếu mất 1-2 gói tin, nó bỏ qua luôn để giữ độ trễ cực thấp thay vì làm khựng toàn bộ video.

Cấu trúc Header thông minh: Mỗi gói RTP có thêm:

Sequence Number: Giúp bên nhận sắp xếp lại các gói tin đến sai thứ tự và biết chính xác bị mất bao nhiêu gói.

Timestamp: Giúp đồng bộ chính xác giữa âm thanh và hình ảnh (tránh hiện tượng tiếng đi trước hình).

Đi cặp với RTCP (RTP Control Protocol): RTP lo chở hàng, còn RTCP chạy song song để báo cáo tình trạng đường truyền (độ trễ, tỷ lệ mất gói, jitter) giúp bên gửi tự động giảm chất lượng video khi mạng yếu.

Hạn chế: Bản thân RTP không có tính năng điều khiển (Play/Pause) và không tự mã hóa dữ liệu (muốn mã hóa phải dùng phiên bản SRTP).

# --- RSTP
RTSP là giao thức dùng để thiết lập và điều khiển phiên phát trực tuyến, chạy mặc định trên TCP port 554.
Không trực tiếp chở video: Rất nhiều người nhầm lẫn điểm này. RTSP hoạt động giống hệt một chiếc điều khiển TV với các lệnh cú pháp tương tự HTTP như DESCRIBE, SETUP, PLAY, PAUSE, TEARDOWN. Sau khi bắt tay xong bằng RTSP, dữ liệu video thực tế sẽ được đẩy qua giao thức RTP (hoặc đôi khi bọc ngược lại vào chính kết nối TCP của RTSP để dễ vượt tường lửa).

Ứng dụng phổ biến: Chuẩn mặc định trên hầu hết Camera IP (CCTV), thiết bị nhúng phát luồng video, và các phần mềm như VLC, FFmpeg.

Hạn chế lớn nhất: Trình duyệt web (Chrome, Firefox, Safari) không hỗ trợ phát trực tiếp link rtsp://.

# --- WebRTC

3. WebRTC (Web Real-Time Communication) — "Bộ giải pháp trọn gói cho Web & P2P"
WebRTC không phải là một giao thức đơn lẻ mà là một bộ tiêu chuẩn mã nguồn mở tích hợp sẵn trong mọi trình duyệt hiện đại và app di động, cho phép truyền video, âm thanh và dữ liệu trực tiếp Peer-to-Peer (P2P) với độ trễ cực thấp (thường dưới 500ms).

WebRTC giải quyết toàn bộ những thứ mà RTP/RTSP còn thiếu bằng cách gom 4 mảnh ghép vào làm một:

SDP (Session Description Protocol): Hai bên thỏa thuận trước về định dạng nén (H.264, VP8, Opus), độ phân giải qua một kênh trung gian (Signaling Server như WebSocket).

ICE (STUN / TURN): Tự động thực hiện đục lỗ vượt NAT (NAT Traversal) để 2 thiết bị ở 2 mạng nhà khác nhau nối thẳng được với nhau.

SRTP + DTLS: Bắt buộc mã hóa toàn bộ luồng dữ liệu đầu cuối (dùng chính RTP nhưng có thêm lớp mã hóa bảo mật).

DataChannel (chạy trên SCTP): Ngoài video/audio, WebRTC còn mở được kênh truyền dữ liệu tùy ý (chat, gửi file, gửi lệnh điều khiển robot từ xa) với độ trễ thấp hơn WebSocket.



# --- VPN
1. VPN (Virtual Private Network) là gì?
VPN là công nghệ tạo ra một đường hầm mã hóa (encrypted tunnel) nối thiết bị của bạn tới một máy chủ VPN hoặc mạng nội bộ ở xa thông qua Internet công cộng.

Khác gì với Proxy / SOCKS5? Proxy thường chỉ hoạt động ở cấp ứng dụng (trình duyệt, app nào cấu hình thì app đó đi qua Proxy) và không mã hóa dữ liệu. Ngược lại, VPN hoạt động ở cấp hệ điều hành: nó tạo ra một card mạng ảo, định tuyến toàn bộ lưu lượng của máy đi qua đó và mã hóa toàn bộ trước khi đẩy ra card mạng thật (Wi-Fi/Ethernet).

# --- L2 , L3
2. L2 và L3 trong mô hình mạng là gì?
Trong mô hình OSI (7 tầng), L2 và L3 là hai tầng cốt lõi quyết định cách dữ liệu di chuyển:

L2 (Layer 2 - Data Link Layer / Tầng liên kết dữ liệu):

Đơn vị dữ liệu: Ethernet Frame.

Định danh bằng: Địa chỉ MAC (gắn cứng trên card mạng).

Thiết bị đại diện: Switch.

Phạm vi: Chỉ hoạt động trong cùng một mạng LAN. Hỗ trợ gói tin Broadcast (gửi cho toàn bộ máy trong mạng, ví dụ giao thức ARP để tìm địa chỉ MAC, tìm phòng chơi game LAN, chia sẻ máy in nội bộ).

L3 (Layer 3 - Network Layer / Tầng mạng):

Đơn vị dữ liệu: IP Packet (gói tin IP).

Định danh bằng: Địa chỉ IP (IPv4 / IPv6).

Thiết bị đại diện: Router.

Phạm vi: Dùng để định tuyến (Routing) xuyên qua nhiều mạng khác nhau trên toàn cầu (Internet). Không truyền các gói tin Broadcast của mạng LAN đi xa.


# --- TUN TAP

3. TUN và TAP là gì?
Để phần mềm VPN (như WireGuard, OpenVPN, Tailscale) có thể can thiệp vào lưu lượng mạng của hệ điều hành, nhân hệ điều hành (Kernel) cung cấp 2 loại card mạng ảo (Virtual Network Interface) là TUN và TAP:

TUN (Network Tunnel) — Hoạt động ở L3:

Chỉ xử lý các IP Packet (không có phần Ethernet Header hay địa chỉ MAC).

Nhẹ, ít dữ liệu thừa (overhead thấp), tốc độ cao.

Là chuẩn mặc định của hầu hết các VPN hiện đại: WireGuard, Tailscale, OpenVPN (chế độ mặc định), và là loại duy nhất được hỗ trợ chính thức trên Android / iOS.

TAP (Network Tap) — Hoạt động ở L2:

Giả lập một card mạng Ethernet hoàn chỉnh, xử lý nguyên vẹn Ethernet Frame (có đủ địa chỉ MAC ảo, hỗ trợ ARP, Broadcast và cả các giao thức không phải IP).

Cho phép gộp 2 mạng LAN ở hai nơi khác nhau thành một mạng LAN duy nhất (Ethernet Bridging) như thể cắm chung vào một cục Switch vật lý.

Tốn băng thông hơn (do phải gánh thêm Ethernet Header và các gói tin Broadcast rác của mạng LAN).

# --- SMTP
SMTP là giao thức chuẩn dùng để đẩy (gửi và chuyển tiếp) thư điện tử từ thiết bị người dùng tới máy chủ email, hoặc từ máy chủ email này sang máy chủ email khác.

Điểm cần lưu ý là SMTP chỉ lo chiều gửi đi, không lo chiều đọc thư. Để tải hoặc đồng bộ thư về hộp thư đến (Inbox), thiết bị người nhận cần dùng giao thức khác là IMAP hoặc POP3.

Nhìn vào sơ đồ trên, đường đi của một email tách thành 2 chặng rõ rệt: thiết bị của bạn (you) gửi thư qua SMTP lên SMTP server, máy chủ này chuyển tiếp tiếp qua the internet bằng SMTP tới máy chủ đích (POP/IMAP server). Cuối cùng, người nhận (user) dùng POP/IMAP để kéo nội dung thư về máy.

Các cổng (Port) phổ biến
Port 25 (Relay giữa các Server): Dùng để các máy chủ email chuyển tiếp thư cho nhau (tìm máy chủ đích thông qua bản ghi MX trong DNS). Đa số nhà mạng gia đình thường chặn chiều ra port 25 để ngăn máy tính nhiễm mã độc gửi thư rác (spam).

Port 587 (Submission — Khuyên dùng): Cổng chuẩn để ứng dụng hoặc code backend gửi email lên SMTP Server, thường đi kèm xác thực tài khoản và cơ chế STARTTLS (nâng cấp kết nối từ thường lên mã hóa TLS).

Port 465 (SMTPS): Mở kết nối mã hóa TLS ngay từ đầu (Implicit TLS) trước khi trao đổi bất kỳ lệnh SMTP nào.

Cơ chế lệnh và bảo mật
Khi gửi một email, Client và Server trao đổi các lệnh dạng văn bản theo trình tự: EHLO (chào hỏi) → AUTH (đăng nhập) → MAIL FROM (địa chỉ gửi) → RCPT TO (địa chỉ nhận) → DATA (nội dung thư, kết thúc bằng một dấu . đứng riêng một dòng) → QUIT.

Vì thiết kế gốc của SMTP không có cơ chế xác minh người gửi có thực sự sở hữu tên miền hay không, hệ thống email hiện đại thường phải cấu hình thêm 3 tiêu chuẩn lưu trong bản ghi TXT của DNS: SPF, DKIM và DMARC để chống giả mạo và hạn chế rơi vào hộp thư rác.

# --- FTP
2. FTP (File Transfer Protocol) — Giao thức truyền file cổ điển
FTP là một trong những giao thức truyền tải file lâu đời nhất trên Internet. Điểm khác biệt lớn nhất của FTP so với đa số giao thức khác là nó sử dụng 2 kết nối TCP riêng biệt song song:

Kênh điều khiển (command channel, mặc định port 21): Luôn mở trong suốt phiên làm việc để gửi lệnh (USER, PASS, LIST xem danh sách, RETR tải về, STOR tải lên) và nhận mã trạng thái.

Kênh dữ liệu (data channel): Chỉ mở tạm thời khi cần truyền nội dung file hoặc danh sách thư mục thực tế.
Chính kiến trúc 2 kênh này khiến FTP sinh ra 2 chế độ hoạt động khác nhau và thường xuyên xung đột với NAT / Firewall:

Active Mode FTP: Client chủ động mở command channel tới port 21 của Server, sau đó tự mở một port cục bộ và báo cho Server biết thông qua lệnh PORT (PORT command). Ngay sau đó, Server sẽ chủ động mở data channel từ port 20 gọi ngược vào thiết bị của Client. Chế độ này rất dễ bị lỗi nếu Client đứng sau Router NAT gia đình hoặc Firewall, vì kết nối gọi ngược từ ngoài vào sẽ bị chặn.

Passive Mode FTP: Sau khi mở command channel tới port 21, Client xin chuyển sang chế độ thụ động (PASV). Server sẽ tự mở một port ngẫu nhiên rồi gửi số port đó về cho Client trong thông điệp 227 response. Tiếp đó, Client chủ động mở luôn data channel từ một random port đi ra kết nối tới port Server vừa báo. Chế độ này vượt NAT phía Client tốt hơn, nhưng phía Server vẫn phải mở sẵn cả một dải port dữ liệu trên Firewall.

Hạn chế bảo mật và giao thức thay thế
Bản gốc FTP truyền cả mật khẩu lẫn dữ liệu dưới dạng văn bản thuần (plaintext). Trong thực tế hiện nay, FTP thuần ít được dùng trên Internet công cộng và thường được thay bằng:

FTPS (FTP over TLS): Giữ nguyên kiến trúc FTP nhưng bọc thêm lớp mã hóa TLS.

SFTP (SSH File Transfer Protocol): Thực chất không liên quan gì đến FTP về mặt kiến trúc — nó là một phân hệ chạy bên trong SSH, chỉ dùng duy nhất 1 kết nối TCP trên port 22, mã hóa sẵn toàn bộ và đi qua NAT/Firewall gọn gàng hơn nhiều.

# ---WebDAV
3. WebDAV (Web Distributed Authoring and Versioning)
WebDAV là bộ mở rộng của giao thức HTTP/1.1, cho phép biến một máy chủ web thành không gian lưu trữ và cộng tác file từ xa. Thay vì chỉ tải trang web, bạn có thể gắn (mount) thẳng một thư mục từ xa thành một ổ đĩa mạng ngay trong Windows File Explorer, macOS Finder hoặc Linux.

Các phương thức HTTP mở rộng
Ngoài các phương thức quen thuộc (GET, PUT, DELETE), WebDAV bổ sung thêm loạt phương thức riêng để thao tác file trực tiếp trên Server:

PROPFIND / PROPPATCH: Đọc danh sách thư mục và chỉnh sửa siêu dữ liệu (metadata như dung lượng, thời gian sửa đổi) bằng định dạng XML.

MKCOL: Tạo thư mục mới (Collection).

COPY / MOVE: Sao chép hoặc di chuyển file ngay trên Server mà không cần tải về máy rồi upload ngược lên.

LOCK / UNLOCK: Khóa file khi đang có người chỉnh sửa để tránh trường hợp hai người ghi đè làm mất dữ liệu của nhau.

Tại sao WebDAV rất hợp với mô hình Self-host (Nginx / Cloudflare)?
Khác với FTP phải vật lộn với nhiều port phụ, WebDAV chạy hoàn toàn trên 1 cổng duy nhất của HTTP/HTTPS (80 / 443). Nhờ đó, nó:

Vượt NAT, Firewall và Reverse Proxy dễ dàng: Bạn có thể cấu hình thẳng một đường dẫn trên Nginx hoặc đẩy qua Cloudflare Tunnel (lưu ý giới hạn dung lượng file/băng thông của gói Free).

Tận dụng sẵn bảo mật web: Chạy qua HTTPS (TLS), hỗ trợ xác thực HTTP Basic Auth, Digest hoặc OAuth/Token.

Ứng dụng rộng rãi: Là nền tảng đồng bộ của Nextcloud, ownCloud, công cụ sao lưu rclone và nhiều dòng NAS. Ngoài ra, hai chuẩn mở rộng rất phổ biến từ WebDAV là CalDAV (đồng bộ lịch) và CardDAV (đồng bộ danh bạ).