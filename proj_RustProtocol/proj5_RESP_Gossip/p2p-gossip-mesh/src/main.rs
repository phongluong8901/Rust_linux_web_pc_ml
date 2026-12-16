// Sang Bước 3 (bước cuối của p2p-gossip-mesh & toàn bộ lộ trình 5 nhóm): tích hợp Identify (trao đổi phiên bản giao thức, địa chỉ lắng nghe) và Ping (đo độ trễ RTT theo thời gian thực tới từng peer), bổ sung lệnh /peers để xem danh sách node đang kết nối và tự động gọi kademlia.bootstrap() khi phát hiện peer mới.

use futures::StreamExt;
use libp2p::{
    gossipsub,
    identify, // [M] Trao đổi thông tin định danh (agent version, listen_addrs) giữa các peer
    kad,
    mdns,
    noise,
    ping, // [M] Đo độ trễ RTT định kỳ và giữ sống kết nối tới từng peer
    swarm::{NetworkBehaviour, SwarmEvent},
    tcp,
    yamux,
    Multiaddr,
    PeerId, // [M] Dùng làm khóa lưu độ trễ RTT trong HashMap
};
use std::collections::{hash_map::DefaultHasher, HashMap}; // [M] Thêm HashMap lưu RTT mới nhất của từng Peer
use std::error::Error;
use std::hash::{Hash, Hasher};
use std::time::Duration;
use tokio::io::{self, AsyncBufReadExt, BufReader};

#[derive(NetworkBehaviour)]
struct MeshBehaviour {
    gossipsub: gossipsub::Behaviour,
    mdns: mdns::tokio::Behaviour,
    kademlia: kad::Behaviour<kad::store::MemoryStore>,
    identify: identify::Behaviour, // [M] Giao thức Identify
    ping: ping::Behaviour,         // [M] Giao thức Ping đo RTT
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut swarm = libp2p::SwarmBuilder::with_new_identity()
        .with_tokio()
        .with_tcp(
            tcp::Config::default(),
            noise::Config::new,
            yamux::Config::default,
        )?
        .with_behaviour(|key| {
            let peer_id = key.public().to_peer_id();

            let message_id_fn = |message: &gossipsub::Message| {
                let mut s = DefaultHasher::new();
                message.data.hash(&mut s);
                gossipsub::MessageId::from(s.finish().to_string())
            };

            let gossipsub_config = gossipsub::ConfigBuilder::default()
                .heartbeat_interval(Duration::from_secs(1))
                .validation_mode(gossipsub::ValidationMode::Strict)
                .message_id_fn(message_id_fn)
                .build()
                .map_err(io::Error::other)?;

            let gossipsub = gossipsub::Behaviour::new(
                gossipsub::MessageAuthenticity::Signed(key.clone()),
                gossipsub_config,
            )?;

            let mdns = mdns::tokio::Behaviour::new(mdns::Config::default(), peer_id)?;

            let store = kad::store::MemoryStore::new(peer_id);
            let mut kademlia = kad::Behaviour::new(peer_id, store);
            kademlia.set_mode(Some(kad::Mode::Server));

            // [M] Khởi tạo Identify kèm tên giao thức riêng của mạng lưới
            let identify = identify::Behaviour::new(
                identify::Config::new("/rust-mesh/1.0.0".to_string(), key.public())
                    .with_agent_version("p2p-gossip-mesh/0.1.0".to_string()),
            );

            // [M] Khởi tạo Ping tự động đo độ trễ RTT mỗi 10 giây
            let ping = ping::Behaviour::new(
                ping::Config::new().with_interval(Duration::from_secs(10)),
            );

            Ok(MeshBehaviour {
                gossipsub,
                mdns,
                kademlia,
                identify, // [M]
                ping,     // [M]
            })
        })?
        .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(60)))
        .build();

    let local_peer_id = *swarm.local_peer_id();
    println!("[P2P NODE] Khoi dong voi PeerId: {local_peer_id}");

    let topic = gossipsub::IdentTopic::new("rust-mesh-chat");
    swarm.behaviour_mut().gossipsub.subscribe(&topic)?;

    let listen_addr: Multiaddr = "/ip4/0.0.0.0/tcp/0".parse()?;
    swarm.listen_on(listen_addr)?;

    // [M] Bảng lưu độ trễ Ping RTT mới nhất của từng PeerId
    let mut peer_rtts: HashMap<PeerId, Duration> = HashMap::new();

    let mut stdin = BufReader::new(io::stdin()).lines();
    println!("Cac lenh ho tro:");
    println!("  - Go text bat ky        : Chat Gossipsub toi toan mang");
    println!("  - /put <key> <value>    : Luu Key-Value len Kademlia DHT");
    println!("  - /get <key>            : Tra cuu Key tu Kademlia DHT");
    println!("  - /peers                : Xem danh sach peer dang ket noi & do tre RTT\n"); // [M]

    loop {
        tokio::select! {
            Ok(Some(line)) = stdin.next_line() => {
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }

                if text == "/peers" { // [M] Liệt kê các peer đang kết nối kèm độ trễ RTT mới nhất
                    let connected: Vec<PeerId> = swarm.connected_peers().copied().collect();
                    println!("[PEERS] Dang ket noi voi {} peer:", connected.len());
                    for pid in connected {
                        let rtt_str = peer_rtts
                            .get(&pid)
                            .map(|d| format!("{:.2} ms", d.as_secs_f64() * 1000.0))
                            .unwrap_or_else(|| "dang do...".to_string());
                        println!("  - {pid} | RTT: {rtt_str}");
                    }
                } else if let Some(rest) = text.strip_prefix("/put ") {
                    let mut parts = rest.splitn(2, ' ');
                    if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
                        let record = kad::Record {
                            key: kad::RecordKey::new(&k),
                            value: v.as_bytes().to_vec(),
                            publisher: None,
                            expires: None,
                        };
                        match swarm.behaviour_mut().kademlia.put_record(record, kad::Quorum::One) {
                            Ok(_) => println!("[DHT -> PUT] Dang luu '{k}' = '{v}' len mang..."),
                            Err(e) => eprintln!("[DHT ERR] Khong the PUT: {e}"),
                        }
                    } else {
                        println!("Cu phap dung: /put <key> <value>");
                    }
                } else if let Some(k) = text.strip_prefix("/get ") {
                    let key = kad::RecordKey::new(&k.trim());
                    swarm.behaviour_mut().kademlia.get_record(key);
                    println!("[DHT -> GET] Dang tra cuu '{}' tren mang P2P...", k.trim());
                } else {
                    match swarm.behaviour_mut().gossipsub.publish(topic.clone(), text.as_bytes()) {
                        Ok(_) => println!("[ME -> MESH] {text}"),
                        Err(e) => eprintln!("[GOSSIP WARN] Chua gui duoc (can it nhat 1 peer ket noi): {e}"),
                    }
                }
            }

            event = swarm.select_next_some() => match event {
                SwarmEvent::NewListenAddr { address, .. } => {
                    println!("[LISTEN] Dang lang nghe tai: {address}/p2p/{local_peer_id}");
                }
                SwarmEvent::Behaviour(MeshBehaviourEvent::Mdns(mdns::Event::Discovered(list))) => {
                    for (peer_id, multiaddr) in list {
                        println!("[mDNS DISCOVERED] Tim thay peer {peer_id} tai {multiaddr}");
                        swarm.behaviour_mut().gossipsub.add_explicit_peer(&peer_id);
                        swarm.behaviour_mut().kademlia.add_address(&peer_id, multiaddr.clone());
                        let _ = swarm.dial(multiaddr);
                    }
                    // [M] Tự động bootstrap bảng định tuyến Kademlia ngay khi có peer mới
                    let _ = swarm.behaviour_mut().kademlia.bootstrap(); // [M]
                }
                SwarmEvent::Behaviour(MeshBehaviourEvent::Mdns(mdns::Event::Expired(list))) => {
                    for (peer_id, _) in list {
                        println!("[mDNS EXPIRED] Peer {peer_id} da ngat ket noi.");
                        swarm.behaviour_mut().gossipsub.remove_explicit_peer(&peer_id);
                        peer_rtts.remove(&peer_id); // [M] Xóa RTT của peer đã rời mạng
                    }
                }
                SwarmEvent::Behaviour(MeshBehaviourEvent::Gossipsub(gossipsub::Event::Message {
                    propagation_source,
                    message,
                    ..
                })) => {
                    let msg = String::from_utf8_lossy(&message.data);
                    println!("[MESH <- {}] {msg}", &propagation_source.to_string()[..12]);
                }
                SwarmEvent::Behaviour(MeshBehaviourEvent::Kademlia(
                    kad::Event::OutboundQueryProgressed { result, .. },
                )) => match result {
                    kad::QueryResult::PutRecord(Ok(kad::PutRecordOk { key })) => {
                        println!("[DHT <- PUT OK] Da luu thanh cong key '{}'", String::from_utf8_lossy(key.as_ref()));
                    }
                    kad::QueryResult::PutRecord(Err(e)) => {
                        eprintln!("[DHT <- PUT ERR] {e:?}");
                    }
                    kad::QueryResult::GetRecord(Ok(kad::GetRecordOk::FoundRecord(
                        kad::PeerRecord { record, .. },
                    ))) => {
                        println!(
                            "[DHT <- GET OK] '{}' = '{}'",
                            String::from_utf8_lossy(record.key.as_ref()),
                            String::from_utf8_lossy(record.value)
                        );
                    }
                    kad::QueryResult::GetRecord(Err(e)) => {
                        eprintln!("[DHT <- GET ERR] Khong tim thay: {e:?}");
                    }
                    _ => {}
                },
                // [M] Nhận thông tin Identify từ peer đối diện và nạp thêm địa chỉ vào Kademlia
                SwarmEvent::Behaviour(MeshBehaviourEvent::Identify(identify::Event::Received {
                    peer_id,
                    info,
                    ..
                })) => {
                    println!(
                        "[IDENTIFY <- {}] agent='{}' | proto='{}'",
                        &peer_id.to_string()[..12],
                        info.agent_version,
                        info.protocol_version
                    );
                    for addr in info.listen_addrs {
                        swarm.behaviour_mut().kademlia.add_address(&peer_id, addr);
                    }
                }
                // [M] Cập nhật độ trễ RTT mỗi khi Ping thành công
                SwarmEvent::Behaviour(MeshBehaviourEvent::Ping(ping::Event {
                    peer,
                    result: Ok(rtt),
                    ..
                })) => {
                    peer_rtts.insert(peer, rtt);
                }
                SwarmEvent::ConnectionEstablished { peer_id, .. } => {
                    println!("[CONNECTED] Da thiet lap kenh ma hoa Noise voi {peer_id}");
                }
                SwarmEvent::ConnectionClosed { peer_id, .. } => {
                    peer_rtts.remove(&peer_id); // [M] Dọn dẹp RTT khi kết nối đóng
                }
                _ => {}
            }
        }
    }
}

// 2. Chạy và kiểm tra toàn bộ tính năng
// Bật 2–3 cửa sổ Terminal bằng cargo run (bật Terminal 1 trước cho biên dịch xong rồi bật các cửa sổ còn lại).
// Quan sát [IDENTIFY <- ...] hiện ngay sau khi các node kết nối.
// Gõ /peers trên bất kỳ cửa sổ nào để xem danh sách PeerId và độ trễ RTT thực tế trong LAN, kết hợp thử chat Gossipsub và /put – /get trên Kademlia DHT.
