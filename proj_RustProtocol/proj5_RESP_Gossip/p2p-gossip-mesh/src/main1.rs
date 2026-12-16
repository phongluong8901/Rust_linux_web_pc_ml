use futures::StreamExt; // Dùng .select_next_some() để lắng nghe luồng sự kiện từ Swarm
use libp2p::{
    gossipsub, // Giao thức lan truyền tin nhắn Pub/Sub dạng lưới (mesh) phi tập trung
    mdns,      // Giao thức tự động tìm kiếm node ngang hàng trong cùng mạng LAN (Multicast DNS)
    noise,     // Giao thức bắt tay mã hóa và xác thực danh tính PeerId
    swarm::{NetworkBehaviour, SwarmEvent}, // Bộ điều phối trung tâm của libp2p
    tcp,       // Tầng truyền tải TCP
    yamux,     // Bộ ghép kênh nhiều luồng logic trên 1 kết nối TCP vật lý
    Multiaddr, // Địa chỉ mạng đa tầng chuẩn libp2p (vd: /ip4/0.0.0.0/tcp/0)
};
use std::collections::hash_map::DefaultHasher; // Băm nội dung tin nhắn để chống lặp vô hạn trong Gossipsub
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::hash::{Hash, Hasher};
use std::time::Duration;
use tokio::io::{self, AsyncBufReadExt, BufReader}; // Đọc tin nhắn gõ từ bàn phím bất đồng bộ

// Kết hợp nhiều giao thức P2P vào một struct duy nhất nhờ macro #[derive(NetworkBehaviour)]
#[derive(NetworkBehaviour)]
struct MeshBehaviour {
    gossipsub: gossipsub::Behaviour,
    mdns: mdns::tokio::Behaviour,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // 1. Khởi tạo Swarm: tự động sinh cặp khóa Ed25519 -> PeerId duy nhất cho node này
    let mut swarm = libp2p::SwarmBuilder::with_new_identity()
        .with_tokio()
        .with_tcp(
            tcp::Config::default(),
            noise::Config::new,
            yamux::Config::default,
        )?
        .with_behaviour(|key| {
            // Hàm sinh MessageId dựa trên nội dung để Gossipsub tự loại bỏ tin trùng lặp
            let message_id_fn = |message: &gossipsub::Message| {
                let mut s = DefaultHasher::new();
                message.data.hash(&mut s);
                gossipsub::MessageId::from(s.finish().to_string())
            };

            let gossipsub_config = gossipsub::ConfigBuilder::default()
                .heartbeat_interval(Duration::from_secs(1)) // Nhịp duy trì lưới mesh mỗi 1 giây
                .validation_mode(gossipsub::ValidationMode::Strict) // Bắt buộc chữ ký mật mã hợp lệ
                .message_id_fn(message_id_fn)
                .build()
                .map_err(io::Error::other)?;

            let gossipsub = gossipsub::Behaviour::new(
                gossipsub::MessageAuthenticity::Signed(key.clone()), // Ký mọi tin gửi đi bằng khóa Ed25519
                gossipsub_config,
            )?;

            // Bật mDNS trên nền runtime Tokio để tự quét tìm các node cùng mạng LAN
            let mdns =
                mdns::tokio::Behaviour::new(mdns::Config::default(), key.public().to_peer_id())?;

            Ok(MeshBehaviour { gossipsub, mdns })
        })?
        .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(60)))
        .build();

    let local_peer_id = *swarm.local_peer_id();
    println!("[P2P NODE] Khoi dong voi PeerId: {local_peer_id}");

    // 2. Đăng ký (Subscribe) vào chủ đề Gossipsub chung của mạng lưới
    let topic = gossipsub::IdentTopic::new("rust-mesh-chat");
    swarm.behaviour_mut().gossipsub.subscribe(&topic)?;

    // 3. Lắng nghe trên cổng TCP ngẫu nhiên (port 0) để có thể mở nhiều terminal cùng lúc
    let listen_addr: Multiaddr = "/ip4/0.0.0.0/tcp/0".parse()?;
    swarm.listen_on(listen_addr)?;

    let mut stdin = BufReader::new(io::stdin()).lines();
    println!("Go noi dung bat ky roi nhan Enter de phat tan toi toan mang P2P...\n");

    // 4. Vòng lặp sự kiện chính: xử lý đồng thời nhập liệu bàn phím và sự kiện mạng P2P
    loop {
        tokio::select! {
            // Nhánh 1: Đọc dòng chat từ người dùng và publish vào mạng lưới Gossipsub
            Ok(Some(line)) = stdin.next_line() => {
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }
                match swarm.behaviour_mut().gossipsub.publish(topic.clone(), text.as_bytes()) {
                    Ok(_) => println!("[ME -> MESH] {text}"),
                    Err(e) => eprintln!("[GOSSIP WARN] Chua gui duoc (can it nhat 1 peer ket noi): {e}"),
                }
            }

            // Nhánh 2: Xử lý các sự kiện từ Swarm (mDNS phát hiện peer, nhận tin Gossipsub...)
            event = swarm.select_next_some() => match event {
                SwarmEvent::NewListenAddr { address, .. } => {
                    println!("[LISTEN] Dang lang nghe tai: {address}/p2p/{local_peer_id}");
                }
                // mDNS tự động phát hiện một node khác vừa bật trong mạng LAN
                SwarmEvent::Behaviour(MeshBehaviourEvent::Mdns(mdns::Event::Discovered(list))) => {
                    for (peer_id, multiaddr) in list {
                        println!("[mDNS DISCOVERED] Tim thay peer {peer_id} tai {multiaddr}");
                        // Thêm peer vào danh sách tin cậy của Gossipsub và chủ động quay số kết nối
                        swarm.behaviour_mut().gossipsub.add_explicit_peer(&peer_id);
                        let _ = swarm.dial(multiaddr);
                    }
                }
                // mDNS báo peer đã rời khỏi mạng LAN
                SwarmEvent::Behaviour(MeshBehaviourEvent::Mdns(mdns::Event::Expired(list))) => {
                    for (peer_id, _) in list {
                        println!("[mDNS EXPIRED] Peer {peer_id} da ngat ket noi.");
                        swarm.behaviour_mut().gossipsub.remove_explicit_peer(&peer_id);
                    }
                }
                // Nhận được tin nhắn lan truyền từ một node khác qua Gossipsub
                SwarmEvent::Behaviour(MeshBehaviourEvent::Gossipsub(gossipsub::Event::Message {
                    propagation_source,
                    message,
                    ..
                })) => {
                    let msg = String::from_utf8_lossy(&message.data);
                    println!("[MESH <- {}] {msg}", &propagation_source.to_string()[..12]);
                }
                SwarmEvent::ConnectionEstablished { peer_id, .. } => {
                    println!("[CONNECTED] Da thiet lap kenh ma hoa Noise voi {peer_id}");
                }
                _ => {}
            }
        }
    }
}

// 4. Chạy và kiểm tra trên 2–3 cửa sổ PowerShell
// Mở 2 hoặc 3 cửa sổ Terminal trong thư mục p2p-gossip-mesh và chạy cùng một lệnh (không cần truyền port vì mỗi node tự xin port ngẫu nhiên và tự tìm thấy nhau qua mDNS):
// cargo run
// Quan sát:
// Ngay khi bật Terminal thứ 2, cả 2 cửa sổ tự động in [mDNS DISCOVERED] và [CONNECTED] Da thiet lap kenh ma hoa Noise....
// Gõ một câu bất kỳ ở Terminal 1 rồi nhấn Enter → Terminal 2 và Terminal 3 lập tức nhận tin nhắn qua Gossipsub mà không cần bất kỳ Server trung tâm nào!
