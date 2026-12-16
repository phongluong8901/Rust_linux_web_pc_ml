// Sang Bước 3 (bước cuối của mini-raft-kv & Nhóm 5): hoàn thiện Client Auto-Redirect (gọi set vào bất kỳ Follower nào cũng tự động chuyển hướng sang đúng Leader) và Log Catch-up (next_index backtracking) (khi một node bị tắt giữa chừng rồi bật lại, Leader tự động lùi chỉ số log và bơm bù toàn bộ bản ghi đã bỏ lỡ).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LogEntry {
    term: u64,
    key: String,
    value: String,
}

#[derive(Debug, Serialize, Deserialize)]
enum RaftRpc {
    RequestVote {
        term: u64,
        candidate_id: u64,
        last_log_index: usize,
        last_log_term: u64,
    },
    RequestVoteResp {
        term: u64,
        vote_granted: bool,
    },
    AppendEntries {
        term: u64,
        leader_id: u64,
        prev_log_index: usize,
        prev_log_term: u64,
        entries: Vec<LogEntry>,
        leader_commit: usize,
    },
    AppendEntriesResp {
        term: u64,
        success: bool,
        match_index: usize, // [M] Chỉ số log cao nhất Follower đã đồng bộ khớp với Leader
    },
    ClientSet { key: String, value: String },
    ClientGet { key: String },
    ClientResp {
        ok: bool,
        value: Option<String>,
        leader_id: Option<u64>,
        message: String,
    },
}

struct RaftState {
    id: u64,
    role: Role,
    current_term: u64,
    voted_for: Option<u64>,
    leader_id: Option<u64>,
    last_heartbeat: Instant,
    election_timeout: Duration,
    log: Vec<LogEntry>,
    commit_index: usize,
    last_applied: usize,
    kv: HashMap<String, String>,
    next_index: HashMap<u64, usize>, // [M] Chỉ số log kế tiếp Leader cần gửi cho từng Follower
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
            log: vec![LogEntry {
                term: 0,
                key: String::new(),
                value: String::new(),
            }],
            commit_index: 0,
            last_applied: 0,
            kv: HashMap::new(),
            next_index: HashMap::new(), // [M]
        }
    }

    fn last_log_index(&self) -> usize {
        self.log.len() - 1
    }

    fn last_log_term(&self) -> u64 {
        self.log[self.last_log_index()].term
    }

    fn apply_committed(&mut self) {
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
    for (peer_id, peer_addr) in peers {
        let pid = *peer_id;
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
            (pid, send_rpc(&addr, &req).await)
        }));
    }

    let mut acks = 1_usize;
    for h in handles {
        if let Ok((pid, Some(RaftRpc::AppendEntriesResp { term: resp_term, success, match_index }))) = h.await {
            let mut st = state.lock().await;
            if resp_term > st.current_term {
                st.become_follower(resp_term, None);
                return 0;
            }
            if success {
                acks += 1;
                st.next_index.insert(pid, match_index + 1); // [M] Cập nhật vị trí log đã khớp cho Follower
            }
        }
    }
    acks
}

async fn handle_rpc(
    rpc: RaftRpc,
    state: &Arc<Mutex<RaftState>>,
    peers: &[(u64, String)],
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
                    match_index: 0, // [M]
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

            // [M] Nếu Follower thiếu log (prev_log_index vượt quá độ dài log hiện có) hoặc lệch term -> trả false để Leader lùi next_index
            if prev_log_index >= st.log.len() || st.log[prev_log_index].term != prev_log_term {
                return RaftRpc::AppendEntriesResp {
                    term: st.current_term,
                    success: false,
                    match_index: st.last_log_index(), // [M]
                };
            }

            if !entries.is_empty() {
                st.log.truncate(prev_log_index + 1);
                st.log.extend(entries);
            }

            if leader_commit > st.commit_index {
                st.commit_index = leader_commit.min(st.last_log_index());
                st.apply_committed();
            }

            RaftRpc::AppendEntriesResp {
                term: st.current_term,
                success: true,
                match_index: st.last_log_index(), // [M] Báo lại chỉ số log mới nhất đã khớp
            }
        }

        RaftRpc::ClientSet { key, value } => {
            let prev_index = {
                let mut st = state.lock().await;
                if st.role != Role::Leader {
                    return RaftRpc::ClientResp {
                        ok: false,
                        value: None,
                        leader_id: st.leader_id,
                        message: format!(
                            "Node {} la Follower, Leader hien tai la Node {:?}",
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
            match_index: 0,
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
                        // [M] Khởi tạo next_index cho tất cả Follower ngay khi đắc cử Leader
                        let next_idx = st.last_log_index() + 1; // [M]
                        for (id, _) in CLUSTER { // [M]
                            if id != my_id { // [M]
                                st.next_index.insert(id, next_idx); // [M]
                            } // [M]
                        } // [M]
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

// [M] Heartbeat kiêm luôn nhiệm vụ phát hiện Follower tụt hậu và bơm bù các LogEntry còn thiếu
async fn send_heartbeats(state: Arc<Mutex<RaftState>>, peers: Vec<(u64, String)>) {
    let plan: Vec<(u64, String, u64, usize, u64, Vec<LogEntry>, usize)> = {
        let st = state.lock().await;
        if st.role != Role::Leader {
            return;
        }
        let last_idx = st.last_log_index();
        peers
            .iter()
            .map(|(peer_id, peer_addr)| {
                let next_idx = (*st.next_index.get(peer_id).unwrap_or(&(last_idx + 1)))
                    .clamp(1, last_idx + 1); // [M] Vị trí log tiếp theo cần gửi cho peer này
                let prev_idx = next_idx - 1; // [M]
                let prev_term = st.log[prev_idx].term; // [M]
                let entries = st.log[next_idx..].to_vec(); // [M] Rỗng nếu đã đồng bộ; chứa log thiếu nếu peer tụt hậu
                (
                    *peer_id,
                    peer_addr.clone(),
                    st.current_term,
                    prev_idx,
                    prev_term,
                    entries,
                    st.commit_index,
                )
            })
            .collect()
    };

    for (peer_id, peer_addr, term, prev_idx, prev_term, entries, leader_commit) in plan {
        let st_ref = Arc::clone(&state);
        let sent_count = entries.len();
        tokio::spawn(async move {
            let req = RaftRpc::AppendEntries {
                term,
                leader_id: { st_ref.lock().await.id },
                prev_log_index: prev_idx,
                prev_log_term: prev_term,
                entries,
                leader_commit,
            };
            if let Some(RaftRpc::AppendEntriesResp {
                term: resp_term,
                success,
                match_index,
            }) = send_rpc(&peer_addr, &req).await
            {
                let mut st = st_ref.lock().await;
                if resp_term > st.current_term {
                    println!(
                        "[Node {}] Phat hien Term cao hon ({}) -> lui ve Follower!",
                        st.id, resp_term
                    );
                    st.become_follower(resp_term, None);
                    return;
                }
                if st.role != Role::Leader || st.current_term != term {
                    return;
                }

                if success {
                    st.next_index.insert(peer_id, match_index + 1);
                    if sent_count > 0 { // [M] In thông báo khi vừa bơm bù log thành công cho node khởi động lại
                        println!(
                            "[Node {} | CATCH-UP] Da dong bo bu {} ban ghi cho Node {} (toi index #{})",
                            st.id, sent_count, peer_id, match_index
                        );
                    }
                } else {
                    // [M] Follower báo lệch log -> lùi next_index xuống 1 bước để nhịp sau gửi bù
                    let cur = *st.next_index.get(&peer_id).unwrap_or(&1);
                    let backed_off = cur.saturating_sub(1).max(1);
                    st.next_index.insert(peer_id, backed_off);
                    println!(
                        "[Node {} | SYNC] Node {} thieu log -> lui next_index ve #{}",
                        st.id, peer_id, backed_off
                    );
                }
            }
        });
    }
}

fn addr_of(node_id: u64) -> Result<&'static str, Box<dyn Error>> {
    CLUSTER
        .iter()
        .find(|(id, _)| *id == node_id)
        .map(|(_, addr)| *addr)
        .ok_or_else(|| "Chi ho tro Node ID: 1, 2 hoac 3".into())
}

// [M] Client SET hỗ trợ tự động Redirect: nếu gọi nhầm Follower sẽ tự chuyển sang Leader
async fn run_client_set(mut target_id: u64, key: String, value: String) -> Result<(), Box<dyn Error>> {
    for _attempt in 1..=5 {
        let addr = addr_of(target_id)?;
        match send_rpc(
            addr,
            &RaftRpc::ClientSet {
                key: key.clone(),
                value: value.clone(),
            },
        )
        .await
        {
            Some(RaftRpc::ClientResp {
                ok: true,
                value,
                message,
                ..
            }) => {
                println!("[CLIENT <- Node {target_id}] THANH CONG: {key} = {value:?} | {message}");
                return Ok(());
            }
            Some(RaftRpc::ClientResp {
                ok: false,
                leader_id: Some(lid),
                message,
                ..
            }) if lid != target_id => {
                println!("[CLIENT | REDIRECT] {message} -> Tu dong chuyen toi Node {lid}...");
                target_id = lid; // [M] Đổi đích sang đúng Leader và gọi lại ngay
            }
            _ => {
                println!("[CLIENT] Node {target_id} chua san sang/dang bau cu, thu node tiep theo...");
                target_id = (target_id % 3) + 1;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
    Err("Khong tim thay Leader kha dung sau 5 lan thu".into())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("1");

    match cmd {
        "set" => {
            let node_id: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
            let key = args.get(2).cloned().unwrap_or_else(|| "k1".to_string());
            let value = args.get(3).cloned().unwrap_or_else(|| "v1".to_string());
            run_client_set(node_id, key, value).await?; // [M]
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
// 2. Chạy và kiểm tra Auto-Redirect & Log Catch-up
// Bước A — Bật cả 3 node (cargo run -- 1, cargo run -- 2, cargo run -- 3):
// # Cố tình gửi lệnh SET vào Node 1 (kể cả khi Node 1 đang là Follower -> tự động redirect sang Leader)
// cargo run -- set 1 firmware "v3.2.0"
// Bước B — Thử nghiệm tắt 1 Follower rồi bật lại để kiểm chứng Catch-up Log:
// Nhấn Ctrl + C tắt Node 3.
// Ghi thêm 2 key mới (cụm vẫn đạt Quorum 2/3 nên commit bình thường):
// cargo run -- set 1 mode "autonomous"
// cargo run -- set 1 battery "98%"
// Bật lại Node 3 (cargo run -- 3) → quan sát Leader tự động lùi next_index và bơm bù toàn bộ 3 bản ghi (CATCH-UP), sau đó chạy cargo run -- get 3 battery sẽ thấy "98%" đã đồng bộ đầy đủ!
