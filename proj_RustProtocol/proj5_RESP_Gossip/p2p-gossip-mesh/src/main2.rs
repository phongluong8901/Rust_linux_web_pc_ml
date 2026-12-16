// Sang Bước 2 của p2p-gossip-mesh: tích hợp Kademlia DHT (kad::Behaviour) vào MeshBehaviour để lưu trữ (/put) và truy xuất (/get) cặp Key-Value phân tán trên toàn mạng P2P — bạn ghi ở Terminal 1 rồi tra cứu ở Terminal 2 hoặc 3 mà không cần biết node nào đang giữ dữ liệu.

use futures::StreamExt;
use libp2p::{
    gossipsub,
    kad, // [M] Giao thức Bảng băm phân tán (Kademlia DHT) để lưu & tra cứu Key-Value P2P
    mdns,
    noise,
    swarm::{NetworkBehaviour, SwarmEvent},
    tcp,
    yamux,
    Multiaddr,
};
use std::collections::hash_map::DefaultHasher;
use std::error::Error;
use std::hash::{Hash, Hasher};
use std::time::Duration;
use tokio::io::{self, AsyncBufReadExt, BufReader};

#[derive(NetworkBehaviour)]
struct MeshBehaviour {
    gossipsub: gossipsub::Behaviour,
    mdns: mdns::tokio::Behaviour,
    kademlia: kad::Behaviour<kad::store::MemoryStore>, // [M] Thêm Kademlia DHT dùng bộ nhớ RAM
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
            let peer_id = key.public().to_peer_id(); // [M] Lấy PeerId dùng chung cho mDNS và Kademlia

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

            // [M] Khởi tạo Kademlia DHT với MemoryStore và ép chế độ Server để node trong LAN nhận lưu trữ ngay
            let store = kad::store::MemoryStore::new(peer_id); // [M]
            let mut kademlia = kad::Behaviour::new(peer_id, store); // [M]
            kademlia.set_mode(Some(kad::Mode::Server)); // [M]

            Ok(MeshBehaviour {
                gossipsub,
                mdns,
                kademlia, // [M]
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

    let mut stdin = BufReader::new(io::stdin()).lines();
    println!("Cac lenh ho tro:"); // [M]
    println!("  - Go text bat ky        : Chat Gossipsub toi toan mang"); // [M]
    println!("  - /put <key> <value>    : Luu Key-Value len Kademlia DHT"); // [M]
    println!("  - /get <key>            : Tra cuu Key tu Kademlia DHT\n"); // [M]

    loop {
        tokio::select! {
            Ok(Some(line)) = stdin.next_line() => {
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }

                // [M] Phân loại lệnh DHT (/put, /get) hoặc tin nhắn chat Gossipsub
                if let Some(rest) = text.strip_prefix("/put ") { // [M]
                    let mut parts = rest.splitn(2, ' '); // [M]
                    if let (Some(k), Some(v)) = (parts.next(), parts.next()) { // [M]
                        let record = kad::Record { // [M]
                            key: kad::RecordKey::new(&k), // [M]
                            value: v.as_bytes().to_vec(), // [M]
                            publisher: None, // [M]
                            expires: None, // [M]
                        }; // [M]
                        // [M] Đẩy bản ghi lên DHT (Quorum::One = chỉ cần ít nhất 1 node lưu thành công)
                        match swarm.behaviour_mut().kademlia.put_record(record, kad::Quorum::One) { // [M]
                            Ok(_) => println!("[DHT -> PUT] Dang luu '{k}' = '{v}' len mang..."), // [M]
                            Err(e) => eprintln!("[DHT ERR] Khong the PUT: {e}"), // [M]
                        } // [M]
                    } else { // [M]
                        println!("Cu phap dung: /put <key> <value>"); // [M]
                    } // [M]
                } else if let Some(k) = text.strip_prefix("/get ") { // [M]
                    let key = kad::RecordKey::new(&k.trim()); // [M]
                    swarm.behaviour_mut().kademlia.get_record(key); // [M] Phát truy vấn tìm kiếm trên bảng định tuyến DHT
                    println!("[DHT -> GET] Dang tra cuu '{}' tren mang P2P...", k.trim()); // [M]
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
                        // [M] Nạp địa chỉ peer mới vào bảng định tuyến (Routing Table) của Kademlia DHT
                        swarm.behaviour_mut().kademlia.add_address(&peer_id, multiaddr.clone()); // [M]
                        let _ = swarm.dial(multiaddr);
                    }
                }
                SwarmEvent::Behaviour(MeshBehaviourEvent::Mdns(mdns::Event::Expired(list))) => {
                    for (peer_id, _) in list {
                        println!("[mDNS EXPIRED] Peer {peer_id} da ngat ket noi.");
                        swarm.behaviour_mut().gossipsub.remove_explicit_peer(&peer_id);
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
                // [M] Xử lý kết quả trả về từ các truy vấn Kademlia DHT (PUT / GET)
                SwarmEvent::Behaviour(MeshBehaviourEvent::Kademlia(
                    kad::Event::OutboundQueryProgressed { result, .. },
                )) => match result { // [M]
                    kad::QueryResult::PutRecord(Ok(kad::PutRecordOk { key })) => { // [M]
                        println!("[DHT <- PUT OK] Da luu thanh cong key '{}'", String::from_utf8_lossy(key.as_ref())); // [M]
                    } // [M]
                    kad::QueryResult::PutRecord(Err(e)) => { // [M]
                        eprintln!("[DHT <- PUT ERR] {e:?}"); // [M]
                    } // [M]
                    kad::QueryResult::GetRecord(Ok(kad::GetRecordOk::FoundRecord(
                        kad::PeerRecord { record, .. },
                    ))) => { // [M]
                        println!( // [M]
                            "[DHT <- GET OK] '{}' = '{}'",
                            String::from_utf8_lossy(record.key.as_ref()),
                            String::from_utf8_lossy(&record.value)
                        );
                    } // [M]
                    kad::QueryResult::GetRecord(Err(e)) => { // [M]
                        eprintln!("[DHT <- GET ERR] Khong tim thay: {e:?}"); // [M]
                    } // [M]
                    _ => {} // [M]
                }, // [M]
                SwarmEvent::ConnectionEstablished { peer_id, .. } => {
                    println!("[CONNECTED] Da thiet lap kenh ma hoa Noise voi {peer_id}");
                }
                _ => {}
            }
        }
    }
}

// 2. Chạy và kiểm tra Kademlia DHT trên 2–3 Terminal
// Bật Terminal 1 (cargo run), đợi biên dịch xong rồi bật Terminal 2 (và Terminal 3) bằng cargo run.
// Đợi thấy [mDNS DISCOVERED] và [CONNECTED] hiện lên.
// Ở Terminal 1, lưu 1 cặp Key-Value lên DHT:
// /put robot-ip 192.168.1.50
// Sang Terminal 2 (hoặc Terminal 3), tra cứu lại key đó từ mạng P2P:
// /get robot-ip
// (Sẽ nhận ngay [DHT <- GET OK] 'robot-ip' = '192.168.1.50'.)
