use serde::{Deserialize, Serialize}; // Macro tuần tự hóa các gói RPC của Raft
use std::env; // Đọc ID của node hiện tại (1, 2 hoặc 3) từ dòng lệnh
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ TCP của từng node trong cụm
use std::sync::Arc; // Chia sẻ trạng thái Raft an toàn giữa các task
use std::time::{Duration, Instant}; // Theo dõi Election Timeout và chu kỳ Heartbeat
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader}; // Đọc/ghi dòng JSON RPC qua TCP
use tokio::net::{TcpListener, TcpStream}; // Socket TCP giao tiếp giữa các node
use tokio::sync::Mutex; // Khóa bảo vệ trạng thái lõi của Raft

// Cấu hình cứng cụm 3 node chạy cục bộ trên 3 cổng khác nhau
const CLUSTER: [(u64, &str); 3] = [
    (1, "127.0.0.1:17001"),
    (2, "127.0.0.1:17002"),
    (3, "127.0.0.1:17003"),
];

// 3 vai trò chuẩn của một node trong thuật toán Raft
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Follower,  // Mặc định khi khởi động: lắng nghe Heartbeat từ Leader
    Candidate, // Hết thời gian chờ Heartbeat: tự tăng Term và đi xin phiếu bầu
    Leader,    // Đạt đa số phiếu (Quorum): phát Heartbeat định kỳ để giữ quyền
}

// Các gói tin RPC trao đổi giữa các node Raft
#[derive(Debug, Serialize, Deserialize)]
enum RaftRpc {
    // Ứng viên (Candidate) gửi đi để xin phiếu bầu
    RequestVote {
        term: u64,
        candidate_id: u64,
    },
    // Phản hồi đồng ý hay từ chối bỏ phiếu
    RequestVoteResp {
        term: u64,
        vote_granted: bool,
    },
    // Leader gửi định kỳ để duy trì quyền (Heartbeat ở Bước 1; mang thêm Log ở Bước 2)
    AppendEntries {
        term: u64,
        leader_id: u64,
    },
    // Phản hồi xác nhận đã nhận Heartbeat
    AppendEntriesResp {
        term: u64,
        success: bool,
    },
}

// Trạng thái lõi của 1 node Raft
struct RaftState {
    id: u64,                  // ID của node hiện tại (1, 2, 3)
    role: Role,               // Vai trò hiện tại
    current_term: u64,        // Nhiệm kỳ hiện tại (luôn tăng dần)
    voted_for: Option<u64>,   // Node đã bỏ phiếu cho ai trong nhiệm kỳ hiện tại
    leader_id: Option<u64>,   // ID của Leader hiện tại (nếu biết)
    last_heartbeat: Instant,  // Mốc thời gian cuối cùng nhận được tín hiệu từ Leader
    election_timeout: Duration, // Ngưỡng chờ ngẫu nhiên (1500ms - 3000ms) trước khi tự ứng cử
}

impl RaftState {
    fn new(id: u64) -> Self {
        Self {
            id,
            role: Role::Follower,
            current_term: 0,
            voted_for: None,
            leader_id: None,
            last_heartbeat: Instant::now(),
            election_timeout: random_election_timeout(),
        }
    }

    // Chuyển về Follower khi thấy Term lớn hơn hoặc nhận Heartbeat hợp lệ
    fn become_follower(&mut self, new_term: u64, leader_id: Option<u64>) {
        if new_term > self.current_term {
            self.current_term = new_term;
            self.voted_for = None; // Reset phiếu bầu cho nhiệm kỳ mới
        }
        self.role = Role::Follower;
        if leader_id.is_some() {
            self.leader_id = leader_id;
        }
        self.last_heartbeat = Instant::now();
        self.election_timeout = random_election_timeout();
    }
}

// Sinh Election Timeout ngẫu nhiên trong khoảng 1500ms..3000ms (chậm vừa đủ để dễ quan sát log)
fn random_election_timeout() -> Duration {
    let ms = 1500 + (rand::random::<u64>() % 1500);
    Duration::from_millis(ms)
}

// Gửi 1 gói RaftRpc tới node đích và chờ nhận lại 1 gói RaftRpc phản hồi (timeout 400ms)
async fn send_rpc(addr: &str, rpc: &RaftRpc) -> Option<RaftRpc> {
    let mut stream = tokio::time::timeout(Duration::from_millis(400), TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;

    let mut payload = serde_json::to_string(rpc).ok()?;
    payload.push('\n');
    stream.write_all(payload.as_bytes()).await.ok()?;
    stream.flush().await.ok()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = tokio::time::timeout(Duration::from_millis(400), reader.read_line(&mut line))
        .await
        .ok()?
        .ok()?;
    if n == 0 {
        return None;
    }
    serde_json::from_str::<RaftRpc>(line.trim()).ok()
}

// Xử lý 1 gói RPC gửi đến node hiện tại
async fn handle_rpc(rpc: RaftRpc, state: &Arc<Mutex<RaftState>>) -> RaftRpc {
    let mut st = state.lock().await;

    match rpc {
        RaftRpc::RequestVote { term, candidate_id } => {
            // Nếu ứng viên có Term lớn hơn -> cập nhật Term và lùi về Follower
            if term > st.current_term {
                st.become_follower(term, None);
            }

            // Chỉ đồng ý bỏ phiếu nếu Term hợp lệ VÀ chưa bỏ phiếu cho ai khác trong Term này
            let can_vote = term == st.current_term
                && (st.voted_for.is_none() || st.voted_for == Some(candidate_id));

            if can_vote {
                st.voted_for = Some(candidate_id);
                st.last_heartbeat = Instant::now(); // Reset đồng hồ chờ bầu cử
                println!(
                    "[Node {} | Term {}] BO PHIEU cho Candidate Node {}",
                    st.id, st.current_term, candidate_id
                );
                RaftRpc::RequestVoteResp {
                    term: st.current_term,
                    vote_granted: true,
                }
            } else {
                RaftRpc::RequestVoteResp {
                    term: st.current_term,
                    vote_granted: false,
                }
            }
        }

        RaftRpc::AppendEntries { term, leader_id } => {
            if term < st.current_term {
                // Từ chối Leader cũ có nhiệm kỳ thấp hơn
                return RaftRpc::AppendEntriesResp {
                    term: st.current_term,
                    success: false,
                };
            }

            let was_leader_changed = st.leader_id != Some(leader_id) || st.role != Role::Follower;
            st.become_follower(term, Some(leader_id));
            if was_leader_changed {
                println!(
                    "[Node {} | Term {}] Cong nhan Leader = Node {}",
                    st.id, st.current_term, leader_id
                );
            }

            RaftRpc::AppendEntriesResp {
                term: st.current_term,
                success: true,
            }
        }

        _ => RaftRpc::AppendEntriesResp {
            term: st.current_term,
            success: false,
        },
    }
}

// Chạy vòng bầu cử khi Follower bị quá thời gian chờ Heartbeat
async fn start_election(state: Arc<Mutex<RaftState>>, peers: Vec<(u64, String)>) {
    let (my_id, election_term) = {
        let mut st = state.lock().await;
        st.current_term += 1;
        st.role = Role::Candidate;
        st.voted_for = Some(st.id); // Tự bỏ 1 phiếu cho chính mình
        st.leader_id = None;
        st.last_heartbeat = Instant::now();
        st.election_timeout = random_election_timeout();
        println!(
            "\n[Node {} | Term {}] HET GIO CHO! Tu ung cu lam Candidate...",
            st.id, st.current_term
        );
        (st.id, st.current_term)
    };

    let quorum = (CLUSTER.len() / 2) + 1; // Cụm 3 node -> cần ít nhất 2 phiếu
    let votes = Arc::new(Mutex::new(1_usize)); // Đã có sẵn 1 phiếu tự bầu

    for (peer_id, peer_addr) in peers {
        let st_ref = Arc::clone(&state);
        let votes_ref = Arc::clone(&votes);
        tokio::spawn(async move {
            let req = RaftRpc::RequestVote {
                term: election_term,
                candidate_id: my_id,
            };

            if let Some(RaftRpc::RequestVoteResp { term, vote_granted }) =
                send_rpc(&peer_addr, &req).await
            {
                let mut st = st_ref.lock().await;
                if term > st.current_term {
                    // Phát hiện cụm đã sang nhiệm kỳ mới hơn -> dừng ứng cử ngay
                    st.become_follower(term, None);
                    return;
                }
                if st.role != Role::Candidate || st.current_term != election_term {
                    return;
                }
                if vote_granted {
                    let mut v = votes_ref.lock().await;
                    *v += 1;
                    println!(
                        "[Node {} | Term {}] Nhan phieu tu Node {} ({}/{})",
                        my_id, election_term, peer_id, *v, CLUSTER.len()
                    );
                    if *v >= quorum {
                        st.role = Role::Leader;
                        st.leader_id = Some(my_id);
                        println!(
                            "=== [Node {} | Term {}] DAC CU LEADER! Bat dau phat Heartbeat ===\n",
                            my_id, election_term
                        );
                    }
                }
            }
        });
    }
}

// Leader phát Heartbeat định kỳ tới toàn bộ Follower
async fn send_heartbeats(state: Arc<Mutex<RaftState>>, peers: Vec<(u64, String)>) {
    let (my_id, term) = {
        let st = state.lock().await;
        if st.role != Role::Leader {
            return;
        }
        (st.id, st.current_term)
    };

    for (_, peer_addr) in peers {
        let st_ref = Arc::clone(&state);
        tokio::spawn(async move {
            let req = RaftRpc::AppendEntries {
                term,
                leader_id: my_id,
            };
            if let Some(RaftRpc::AppendEntriesResp { term: resp_term, .. }) =
                send_rpc(&peer_addr, &req).await
            {
                let mut st = st_ref.lock().await;
                if resp_term > st.current_term {
                    println!(
                        "[Node {}] Phat hien Term cao hon ({}) -> lui ve Follower!",
                        st.id, resp_term
                    );
                    st.become_follower(resp_term, None);
                }
            }
        });
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let my_id: u64 = env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);

    let (_, my_addr_str) = CLUSTER
        .iter()
        .find(|(id, _)| *id == my_id)
        .ok_or("Chi ho tro Node ID: 1, 2 hoac 3")?;
    let my_addr: SocketAddr = my_addr_str.parse()?;

    let peers: Vec<(u64, String)> = CLUSTER
        .iter()
        .filter(|(id, _)| *id != my_id)
        .map(|(id, addr)| (*id, addr.to_string()))
        .collect();

    let state = Arc::new(Mutex::new(RaftState::new(my_id)));
    let listener = TcpListener::bind(my_addr).await?;
    println!("[RAFT NODE {my_id}] Dang lang nghe tai {my_addr} (Role: Follower)");

    // Task 1: Chấp nhận kết nối RPC từ các node khác trong cụm
    let srv_state = Arc::clone(&state);
    tokio::spawn(async move {
        loop {
            if let Ok((mut stream, _)) = listener.accept().await {
                let st = Arc::clone(&srv_state);
                tokio::spawn(async move {
                    let (r, mut w) = stream.split();
                    let mut reader = BufReader::new(r);
                    let mut line = String::new();
                    if let Ok(n) = reader.read_line(&mut line).await {
                        if n > 0 {
                            if let Ok(rpc) = serde_json::from_str::<RaftRpc>(line.trim()) {
                                let resp = handle_rpc(rpc, &st).await;
                                if let Ok(mut json) = serde_json::to_string(&resp) {
                                    json.push('\n');
                                    let _ = w.write_all(json.as_bytes()).await;
                                    let _ = w.flush().await;
                                }
                            }
                        }
                    }
                });
            }
        }
    });

    // Task 2: Vòng lặp định thời chính của Raft (kiểm tra Election Timeout & gửi Heartbeat)
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    loop {
        tick.tick().await;

        let (role, timed_out) = {
            let st = state.lock().await;
            (st.role, st.last_heartbeat.elapsed() >= st.election_timeout)
        };

        match role {
            Role::Leader => {
                // Leader phát Heartbeat mỗi 200ms (nhanh hơn nhiều so với Election Timeout 1.5s-3s)
                send_heartbeats(Arc::clone(&state), peers.clone()).await;
            }
            Role::Follower | Role::Candidate if timed_out => {
                // Hết thời gian chờ Heartbeat -> khởi phát bầu cử nhiệm kỳ mới
                start_election(Arc::clone(&state), peers.clone()).await;
            }
            _ => {}
        }
    }
}

// 4. Chạy và kiểm tra bầu cử Leader & Failover trên 3 cửa sổ PowerShell
// Terminal 1 (Node 1):
// cargo run -- 1
// Terminal 2 (Node 2):
// cargo run -- 2
// Terminal 3 (Node 3):
// cargo run -- 3
// Quan sát:
// Sau ~1.5–3 giây, một node sẽ hết giờ chờ trước, tự tăng Term 1, xin đủ 2/3 phiếu và in DAC CU LEADER!, 2 node còn lại tự động công nhận Leader.
// Thử nghiệm Failover: Nhấn Ctrl + C tắt cửa sổ đang là Leader → sau ~2 giây, 1 trong 2 node còn lại sẽ tự tăng Term 2 và đắc cử Leader mới!
