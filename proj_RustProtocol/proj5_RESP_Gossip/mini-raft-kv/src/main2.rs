// Sang Bước 2 của mini-raft-kv: bổ sung Log Replication, State Machine (Key-Value) và Client CLI (set / get) — khi nhận lệnh SET, Leader sẽ ghi log, sao chép sang các Follower, đạt đa số Quorum (2/3) mới commit và áp dụng vào bảng KV.

use serde::{Deserialize, Serialize};
use std::collections::HashMap; // [M] Bảng Key-Value (State Machine) của mỗi node
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

const CLUSTER: [(u64, &str); 3] = [
    (1, "127.0.0.1:17001"),
    (2, "127.0.0.1:17002"),
    (3, "127.0.0.1:17003"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Follower,
    Candidate,
    Leader,
}

// [M] Một mục nhật ký (Log Entry) lưu lệnh ghi Key-Value kèm nhiệm kỳ sinh ra nó
#[derive(Debug, Clone, Serialize, Deserialize)]
struct LogEntry { // [M]
    term: u64, // [M]
    key: String, // [M]
    value: String, // [M]
} // [M]

#[derive(Debug, Serialize, Deserialize)]
enum RaftRpc {
    RequestVote {
        term: u64,
        candidate_id: u64,
        last_log_index: usize, // [M] Chỉ số log cuối cùng của ứng viên
        last_log_term: u64,    // [M] Term của log cuối cùng để đảm bảo chỉ bầu node có log mới nhất
    },
    RequestVoteResp {
        term: u64,
        vote_granted: bool,
    },
    AppendEntries {
        term: u64,
        leader_id: u64,
        prev_log_index: usize,   // [M] Chỉ số log ngay trước mảng entries mới
        prev_log_term: u64,      // [M] Term tại prev_log_index để Follower kiểm tra khớp log
        entries: Vec<LogEntry>,  // [M] Rỗng nếu là Heartbeat; có phần tử nếu đang sao chép log
        leader_commit: usize,    // [M] Chỉ số commit mới nhất của Leader
    },
    AppendEntriesResp {
        term: u64,
        success: bool,
    },
    // [M] Các gói tin giao tiếp giữa Client CLI và cụm Raft
    ClientSet { key: String, value: String }, // [M]
    ClientGet { key: String }, // [M]
    ClientResp { // [M]
        ok: bool, // [M]
        value: Option<String>, // [M]
        leader_id: Option<u64>, // [M]
        message: String, // [M]
    }, // [M]
}

struct RaftState {
    id: u64,
    role: Role,
    current_term: u64,
    voted_for: Option<u64>,
    leader_id: Option<u64>,
    last_heartbeat: Instant,
    election_timeout: Duration,
    // [M] Nhật ký nhân bản (index 0 là phần tử giả term=0 giúp đánh chỉ số 1-based chuẩn sách Raft)
    log: Vec<LogEntry>, // [M]
    commit_index: usize, // [M] Chỉ số log cao nhất đã được xác nhận bởi Quorum
    last_applied: usize, // [M] Chỉ số log cao nhất đã áp dụng vào bảng KV
    kv: HashMap<String, String>, // [M] State Machine Key-Value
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
            log: vec![LogEntry { // [M] Dummy entry tại index 0
                term: 0,
                key: String::new(),
                value: String::new(),
            }],
            commit_index: 0, // [M]
            last_applied: 0, // [M]
            kv: HashMap::new(), // [M]
        }
    }

    fn last_log_index(&self) -> usize { // [M]
        self.log.len() - 1
    }

    fn last_log_term(&self) -> u64 { // [M]
        self.log[self.last_log_index()].term
    }

    // [M] Áp dụng toàn bộ các mục log đã commit vào bảng Key-Value
    fn apply_committed(&mut self) { // [M]
        while self.last_applied < self.commit_index {
            self.last_applied += 1;
            let entry = &self.log[self.last_applied];
            self.kv.insert(entry.key.clone(), entry.value.clone());
            println!(
                "[Node {} | APPLY #{}] SET '{}' = '{}'",
                self.id, self.last_applied, entry.key, entry.value
            );
        }
    }

    fn become_follower(&mut self, new_term: u64, leader_id: Option<u64>) {
        if new_term > self.current_term {
            self.current_term = new_term;
            self.voted_for = None;
        }
        self.role = Role::Follower;
        if leader_id.is_some() {
            self.leader_id = leader_id;
        }
        self.last_heartbeat = Instant::now();
        self.election_timeout = random_election_timeout();
    }
}

fn random_election_timeout() -> Duration {
    let ms = 1500 + (rand::random::<u64>() % 1500);
    Duration::from_millis(ms)
}

async fn send_rpc(addr: &str, rpc: &RaftRpc) -> Option<RaftRpc> {
    let mut stream = tokio::time::timeout(Duration::from_millis(500), TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;

    let mut payload = serde_json::to_string(rpc).ok()?;
    payload.push('\n');
    stream.write_all(payload.as_bytes()).await.ok()?;
    stream.flush().await.ok()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line))
        .await
        .ok()?
        .ok()?;
    if n == 0 {
        return None;
    }
    serde_json::from_str::<RaftRpc>(line.trim()).ok()
}

// [M] Leader sao chép log từ `prev_index + 1` sang toàn bộ Follower và đếm số node đồng ý
async fn replicate_to_peers(
    state: &Arc<Mutex<RaftState>>,
    peers: &[(u64, String)],
    prev_index: usize,
) -> usize {
    let (my_id, term, prev_term, entries, leader_commit) = {
        let st = state.lock().await;
        if st.role != Role::Leader {
            return 0;
        }
        let entries = st.log[prev_index + 1..].to_vec();
        (st.id, st.current_term, st.log[prev_index].term, entries, st.commit_index)
    };

    let mut handles = Vec::new();
    for (_, peer_addr) in peers {
        let addr = peer_addr.clone();
        let req = RaftRpc::AppendEntries {
            term,
            leader_id: my_id,
            prev_log_index: prev_index,
            prev_log_term: prev_term,
            entries: entries.clone(),
            leader_commit,
        };
        handles.push(tokio::spawn(async move {
            send_rpc(&addr, &req).await
        }));
    }

    let mut acks = 1_usize; // Tính sẵn 1 phiếu của chính Leader
    for h in handles {
        if let Ok(Some(RaftRpc::AppendEntriesResp { term: resp_term, success })) = h.await {
            if resp_term > term {
                state.lock().await.become_follower(resp_term, None);
                return 0;
            }
            if success {
                acks += 1;
            }
        }
    }
    acks
}

async fn handle_rpc(
    rpc: RaftRpc,
    state: &Arc<Mutex<RaftState>>,
    peers: &[(u64, String)], // [M] Cần danh sách peers để Leader thực hiện sao chép log khi nhận ClientSet
) -> RaftRpc {
    match rpc {
        RaftRpc::RequestVote {
            term,
            candidate_id,
            last_log_index,
            last_log_term,
        } => {
            let mut st = state.lock().await;
            if term > st.current_term {
                st.become_follower(term, None);
            }

            // [M] Kiểm tra log của ứng viên có mới ít nhất bằng log của node hiện tại không
            let my_last_term = st.last_log_term();
            let my_last_idx = st.last_log_index();
            let log_ok = last_log_term > my_last_term
                || (last_log_term == my_last_term && last_log_index >= my_last_idx);

            let can_vote = term == st.current_term
                && log_ok
                && (st.voted_for.is_none() || st.voted_for == Some(candidate_id));

            if can_vote {
                st.voted_for = Some(candidate_id);
                st.last_heartbeat = Instant::now();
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

        RaftRpc::AppendEntries {
            term,
            leader_id,
            prev_log_index,
            prev_log_term,
            entries,
            leader_commit,
        } => {
            let mut st = state.lock().await;
            if term < st.current_term {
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

            // [M] Kiểm tra tính khớp log tại prev_log_index
            if prev_log_index >= st.log.len() || st.log[prev_log_index].term != prev_log_term {
                return RaftRpc::AppendEntriesResp {
                    term: st.current_term,
                    success: false,
                };
            }

            // [M] Ghi đè phần đuôi nếu xung đột và nối các mục log mới từ Leader
            if !entries.is_empty() {
                st.log.truncate(prev_log_index + 1);
                st.log.extend(entries);
            }

            // [M] Cập nhật commit_index theo Leader và áp dụng ngay vào State Machine KV
            if leader_commit > st.commit_index {
                st.commit_index = leader_commit.min(st.last_log_index());
                st.apply_committed();
            }

            RaftRpc::AppendEntriesResp {
                term: st.current_term,
                success: true,
            }
        }

        // [M] Xử lý lệnh ghi SET từ Client
        RaftRpc::ClientSet { key, value } => {
            let prev_index = {
                let mut st = state.lock().await;
                if st.role != Role::Leader {
                    return RaftRpc::ClientResp {
                        ok: false,
                        value: None,
                        leader_id: st.leader_id,
                        message: format!(
                            "Node {} la Follower! Hay gui lenh SET toi Leader (Node {:?})",
                            st.id, st.leader_id
                        ),
                    };
                }
                let prev = st.last_log_index();
                let term = st.current_term;
                st.log.push(LogEntry {
                    term,
                    key: key.clone(),
                    value: value.clone(),
                });
                prev
            };

            // [M] Sao chép sang các Follower và kiểm tra đạt Quorum (2/3)
            let acks = replicate_to_peers(state, peers, prev_index).await;
            let quorum = (CLUSTER.len() / 2) + 1;

            if acks >= quorum {
                let mut st = state.lock().await;
                st.commit_index = st.last_log_index();
                st.apply_committed();
                RaftRpc::ClientResp {
                    ok: true,
                    value: Some(value),
                    leader_id: Some(st.id),
                    message: format!("COMMIT thanh cong (Quorum {acks}/{})", CLUSTER.len()),
                }
            } else {
                RaftRpc::ClientResp {
                    ok: false,
                    value: None,
                    leader_id: None,
                    message: format!("Khong dat Quorum ({acks}/{})", CLUSTER.len()),
                }
            }
        }

        // [M] Xử lý lệnh đọc GET từ Client (đọc trực tiếp từ State Machine KV của node)
        RaftRpc::ClientGet { key } => {
            let st = state.lock().await;
            let val = st.kv.get(&key).cloned();
            RaftRpc::ClientResp {
                ok: true,
                value: val,
                leader_id: st.leader_id,
                message: format!("Doc tu Node {} ({:?})", st.id, st.role),
            }
        }

        _ => RaftRpc::AppendEntriesResp {
            term: state.lock().await.current_term,
            success: false,
        },
    }
}

async fn start_election(state: Arc<Mutex<RaftState>>, peers: Vec<(u64, String)>) {
    let (my_id, election_term, last_idx, last_term) = {
        let mut st = state.lock().await;
        st.current_term += 1;
        st.role = Role::Candidate;
        st.voted_for = Some(st.id);
        st.leader_id = None;
        st.last_heartbeat = Instant::now();
        st.election_timeout = random_election_timeout();
        println!(
            "\n[Node {} | Term {}] HET GIO CHO! Tu ung cu lam Candidate...",
            st.id, st.current_term
        );
        (st.id, st.current_term, st.last_log_index(), st.last_log_term())
    };

    let quorum = (CLUSTER.len() / 2) + 1;
    let votes = Arc::new(Mutex::new(1_usize));

    for (peer_id, peer_addr) in peers {
        let st_ref = Arc::clone(&state);
        let votes_ref = Arc::clone(&votes);
        tokio::spawn(async move {
            let req = RaftRpc::RequestVote {
                term: election_term,
                candidate_id: my_id,
                last_log_index: last_idx,
                last_log_term: last_term,
            };

            if let Some(RaftRpc::RequestVoteResp { term, vote_granted }) =
                send_rpc(&peer_addr, &req).await
            {
                let mut st = st_ref.lock().await;
                if term > st.current_term {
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

async fn send_heartbeats(state: Arc<Mutex<RaftState>>, peers: Vec<(u64, String)>) {
    let (my_id, term, prev_idx, prev_term, leader_commit) = {
        let st = state.lock().await;
        if st.role != Role::Leader {
            return;
        }
        (
            st.id,
            st.current_term,
            st.last_log_index(),
            st.last_log_term(),
            st.commit_index,
        )
    };

    for (_, peer_addr) in peers {
        let st_ref = Arc::clone(&state);
        tokio::spawn(async move {
            let req = RaftRpc::AppendEntries {
                term,
                leader_id: my_id,
                prev_log_index: prev_idx,
                prev_log_term: prev_term,
                entries: Vec::new(), // Heartbeat rỗng nhưng mang theo leader_commit mới nhất
                leader_commit,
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

// [M] Hàm phụ tìm địa chỉ TCP theo Node ID
fn addr_of(node_id: u64) -> Result<&'static str, Box<dyn Error>> {
    CLUSTER
        .iter()
        .find(|(id, _)| *id == node_id)
        .map(|(_, addr)| *addr)
        .ok_or_else(|| "Chi ho tro Node ID: 1, 2 hoac 3".into())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("1");

    // [M] Hỗ trợ chạy nhanh Client CLI: `cargo run -- set <node_id> <key> <val>` và `get <node_id> <key>`
    match cmd {
        "set" => {
            let node_id: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
            let key = args.get(2).cloned().unwrap_or_else(|| "k1".to_string());
            let value = args.get(3).cloned().unwrap_or_else(|| "v1".to_string());
            let resp = send_rpc(addr_of(node_id)?, &RaftRpc::ClientSet { key, value }).await;
            println!("[CLIENT <- Node {node_id}] {resp:?}");
            return Ok(());
        }
        "get" => {
            let node_id: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
            let key = args.get(2).cloned().unwrap_or_else(|| "k1".to_string());
            let resp = send_rpc(addr_of(node_id)?, &RaftRpc::ClientGet { key }).await;
            println!("[CLIENT <- Node {node_id}] {resp:?}");
            return Ok(());
        }
        _ => {}
    }

    let my_id: u64 = cmd.parse().unwrap_or(1);
    let my_addr: SocketAddr = addr_of(my_id)?.parse()?;

    let peers: Vec<(u64, String)> = CLUSTER
        .iter()
        .filter(|(id, _)| *id != my_id)
        .map(|(id, addr)| (*id, addr.to_string()))
        .collect();

    let state = Arc::new(Mutex::new(RaftState::new(my_id)));
    let listener = TcpListener::bind(my_addr).await?;
    println!("[RAFT NODE {my_id}] Dang lang nghe tai {my_addr} (Role: Follower)");

    let srv_state = Arc::clone(&state);
    let srv_peers = peers.clone();
    tokio::spawn(async move {
        loop {
            if let Ok((mut stream, _)) = listener.accept().await {
                let st = Arc::clone(&srv_state);
                let p = srv_peers.clone();
                tokio::spawn(async move {
                    let (r, mut w) = stream.split();
                    let mut reader = BufReader::new(r);
                    let mut line = String::new();
                    if let Ok(n) = reader.read_line(&mut line).await {
                        if n > 0 {
                            if let Ok(rpc) = serde_json::from_str::<RaftRpc>(line.trim()) {
                                let resp = handle_rpc(rpc, &st, &p).await;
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

    let mut tick = tokio::time::interval(Duration::from_millis(200));
    loop {
        tick.tick().await;

        let (role, timed_out) = {
            let st = state.lock().await;
            (st.role, st.last_heartbeat.elapsed() >= st.election_timeout)
        };

        match role {
            Role::Leader => {
                send_heartbeats(Arc::clone(&state), peers.clone()).await;
            }
            Role::Follower | Role::Candidate if timed_out => {
                start_election(Arc::clone(&state), peers.clone()).await;
            }
            _ => {}
        }
    }
}

// 2. Chạy và kiểm tra Log Replication
// Terminal 1, 2, 3: Bật 3 node cargo run -- 1, cargo run -- 2, cargo run -- 3 và xem node nào đắc cử Leader (giả sử là Node 2).
// Terminal 4 (Ghi vào Leader và đọc kiểm chứng trên cả 3 node):
// # 1. Ghi key vào Leader (thay 2 bằng ID của Leader thực tế trên máy bạn)
// cargo run -- set 2 robot "microduck-v2"

// # 2. Đọc lại từ Follower (Node 1 và Node 3) -> cả 2 đều đã tự động đồng bộ "microduck-v2"!
// cargo run -- get 1 robot
// cargo run -- get 3 robot
