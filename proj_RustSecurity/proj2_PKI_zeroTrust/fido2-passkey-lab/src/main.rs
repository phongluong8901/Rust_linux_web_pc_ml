use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{Html, IntoResponse, Json},
    routing::{get, post},
    Router,
};
use serde_json::json;
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use webauthn_rs::prelude::{
    Passkey, PasskeyAuthentication, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};

// Lưu thông tin tài khoản và toàn bộ Passkey (khóa công khai + sign_count) đã đăng ký
struct UserRecord {
    user_id: Uuid,
    passkeys: Vec<Passkey>,
}

struct AppState {
    webauthn: Webauthn,
    // Kho tài khoản trong RAM (sẽ nâng cấp lưu bền vững JSON ở Bước 2)
    users: HashMap<String, UserRecord>,
    // Lưu tạm challenge đăng ký/đăng nhập giữa bước start -> finish (dùng 1 lần rồi xóa)
    reg_states: HashMap<String, (Uuid, PasskeyRegistration)>,
    auth_states: HashMap<String, PasskeyAuthentication>,
}

type SharedState = Arc<RwLock<AppState>>;

// =========================================================================
// 1. GIAO DIỆN HTML/JS TEST TRỰC TIẾP TRÊN TRÌNH DUYỆT (http://localhost:18090)
// =========================================================================
const INDEX_HTML: &str = r#"<!DOCTYPE html>
<html lang="vi">
<head>
  <meta charset="utf-8" />
  <title>FIDO2 / Passkey Lab (Rust + Axum)</title>
  <style>
    body { font-family: system-ui, sans-serif; max-width: 720px; margin: 2rem auto; padding: 0 1rem; background: #0f172a; color: #e2e8f0; }
    h1 { color: #38bdf8; margin-bottom: 0.25rem; }
    .hint { color: #94a3b8; font-size: 0.9rem; margin-bottom: 1.5rem; }
    .row { display: flex; gap: 0.5rem; margin-bottom: 1rem; flex-wrap: wrap; }
    input { flex: 1; min-width: 180px; padding: 0.6rem; border-radius: 6px; border: 1px solid #334155; background: #1e293b; color: #f8fafc; }
    button { padding: 0.6rem 1rem; border: none; border-radius: 6px; cursor: pointer; font-weight: 600; }
    .btn-reg { background: #0284c7; color: #fff; }
    .btn-auth { background: #16a34a; color: #fff; }
    .btn-list { background: #475569; color: #fff; }
    pre { background: #020617; border: 1px solid #1e293b; padding: 1rem; border-radius: 8px; overflow-x: auto; white-space: pre-wrap; }
  </style>
</head>
<body>
  <h1>FIDO2 / WebAuthn Passkey Lab</h1>
  <div class="hint">
    Mở đúng địa chỉ <b>http://localhost:18090</b> (không dùng 127.0.0.1).
    Có thể dùng Windows Hello / Touch ID hoặc bật <i>DevTools → WebAuthn → Virtual Authenticator</i>.
  </div>
  <div class="row">
    <input id="username" placeholder="Nhập username (vd: phong)" value="phong" />
    <button class="btn-reg" onclick="registerPasskey()">1. Đăng ký Passkey</button>
    <button class="btn-auth" onclick="loginPasskey()">2. Đăng nhập</button>
    <button class="btn-list" onclick="listUsers()">Xem tài khoản</button>
  </div>
  <pre id="log">Sẵn sàng...</pre>

<script>
const logEl = document.getElementById("log");
const log = (msg) => {
  logEl.textContent = typeof msg === "string" ? msg : JSON.stringify(msg, null, 2);
};

// Chuyển đổi qua lại giữa Base64URL (JSON) và ArrayBuffer (WebAuthn API)
function b64urlToBuf(str) {
  const pad = "=".repeat((4 - (str.length % 4)) % 4);
  const b64 = (str + pad).replace(/-/g, "+").replace(/_/g, "/");
  const raw = atob(b64);
  const buf = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) buf[i] = raw.charCodeAt(i);
  return buf;
}

function bufToB64url(buffer) {
  const bytes = new Uint8Array(buffer);
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function getUsername() {
  return document.getElementById("username").value.trim().toLowerCase();
}

async function registerPasskey() {
  try {
    const user = getUsername();
    if (!user) return log("Vui lòng nhập username.");

    const startRes = await fetch(`/api/register/start/${encodeURIComponent(user)}`, { method: "POST" });
    const startData = await startRes.json();
    if (!startRes.ok) return log(startData);

    const pk = startData.publicKey;
    pk.challenge = b64urlToBuf(pk.challenge);
    pk.user.id = b64urlToBuf(pk.user.id);
    if (pk.excludeCredentials) {
      pk.excludeCredentials = pk.excludeCredentials.map((c) => ({ ...c, id: b64urlToBuf(c.id) }));
    }

    const cred = await navigator.credentials.create({ publicKey: pk });
    const payload = {
      id: cred.id,
      rawId: bufToB64url(cred.rawId),
      type: cred.type,
      response: {
        attestationObject: bufToB64url(cred.response.attestationObject),
        clientDataJSON: bufToB64url(cred.response.clientDataJSON),
        transports: cred.response.getTransports ? cred.response.getTransports() : undefined,
      },
      extensions: {},
    };

    const finRes = await fetch(`/api/register/finish/${encodeURIComponent(user)}`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    log(await finRes.json());
  } catch (err) {
    log("Lỗi đăng ký: " + err);
  }
}

async function loginPasskey() {
  try {
    const user = getUsername();
    if (!user) return log("Vui lòng nhập username.");

    const startRes = await fetch(`/api/login/start/${encodeURIComponent(user)}`, { method: "POST" });
    const startData = await startRes.json();
    if (!startRes.ok) return log(startData);

    const pk = startData.publicKey;
    pk.challenge = b64urlToBuf(pk.challenge);
    if (pk.allowCredentials) {
      pk.allowCredentials = pk.allowCredentials.map((c) => ({ ...c, id: b64urlToBuf(c.id) }));
    }

    const assertion = await navigator.credentials.get({ publicKey: pk });
    const payload = {
      id: assertion.id,
      rawId: bufToB64url(assertion.rawId),
      type: assertion.type,
      response: {
        authenticatorData: bufToB64url(assertion.response.authenticatorData),
        clientDataJSON: bufToB64url(assertion.response.clientDataJSON),
        signature: bufToB64url(assertion.response.signature),
        userHandle: assertion.response.userHandle ? bufToB64url(assertion.response.userHandle) : null,
      },
      extensions: {},
    };

    const finRes = await fetch(`/api/login/finish/${encodeURIComponent(user)}`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    log(await finRes.json());
  } catch (err) {
    log("Lỗi đăng nhập: " + err);
  }
}

async function listUsers() {
  const res = await fetch("/api/users");
  log(await res.json());
}
</script>
</body>
</html>
"#;

async fn index_page() -> Html<&'static str> {
    Html(INDEX_HTML)
}

// =========================================================================
// 2. LUỒNG ĐĂNG KÝ (REGISTRATION): START -> TRÌNH DUYỆT KÝ -> FINISH
// =========================================================================
async fn start_register(
    State(state): State<SharedState>,
    Path(username): Path<String>,
) -> impl IntoResponse {
    let username = username.trim().to_ascii_lowercase();
    if username.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Username khong duoc de trong" })),
        )
            .into_response();
    }

    let mut guard = state.write().await;
    let st = &mut *guard;

    // Giữ nguyên user_id nếu đã tồn tại và đưa các credential cũ vào excludeCredentials
    let (user_id, exclude_creds) = match st.users.get(&username) {
        Some(u) => (
            u.user_id,
            Some(u.passkeys.iter().map(|pk| pk.cred_id().clone()).collect()),
        ),
        None => (Uuid::new_v4(), None),
    };

    match st
        .webauthn
        .start_passkey_registration(user_id, &username, &username, exclude_creds)
    {
        Ok((ccr, reg_state)) => {
            st.reg_states.insert(username.clone(), (user_id, reg_state));
            println!("[REG START] user='{username}' user_id={user_id}");
            (StatusCode::OK, Json(ccr)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("start_passkey_registration loi: {e}") })),
        )
            .into_response(),
    }
}

async fn finish_register(
    State(state): State<SharedState>,
    Path(username): Path<String>,
    Json(reg): Json<RegisterPublicKeyCredential>,
) -> impl IntoResponse {
    let username = username.trim().to_ascii_lowercase();
    let mut guard = state.write().await;
    let st = &mut *guard;

    // Xóa challenge ngay khi lấy ra (one-time challenge) để chống gửi lại
    let Some((user_id, reg_state)) = st.reg_states.remove(&username) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Khong tim thay challenge dang ky (hoac da duoc su dung)" })),
        )
            .into_response();
    };

    match st.webauthn.finish_passkey_registration(&reg, &reg_state) {
        Ok(passkey) => {
            let cred_id = passkey.cred_id().clone();
            let entry = st.users.entry(username.clone()).or_insert_with(|| UserRecord {
                user_id,
                passkeys: Vec::new(),
            });
            entry.passkeys.push(passkey);
            let total = entry.passkeys.len();

            println!("[REG OK] user='{username}' | total_passkeys={total}");
            (
                StatusCode::OK,
                Json(json!({
                    "status": "registered",
                    "username": username,
                    "total_passkeys": total,
                    "credential_id": cred_id
                })),
            )
                .into_response()
        }
        Err(e) => {
            eprintln!("[REG FAIL] user='{username}': {e}");
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("Xac minh dang ky that bai: {e}") })),
            )
                .into_response()
        }
    }
}

// =========================================================================
// 3. LUỒNG XÁC THỰC (AUTHENTICATION): START -> ASSERTION -> FINISH + COUNTER
// =========================================================================
async fn start_login(
    State(state): State<SharedState>,
    Path(username): Path<String>,
) -> impl IntoResponse {
    let username = username.trim().to_ascii_lowercase();
    let mut guard = state.write().await;
    let st = &mut *guard;

    let Some(user) = st.users.get(&username) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("Tai khoan '{username}' chua dang ky passkey") })),
        )
            .into_response();
    };

    if user.passkeys.is_empty() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Tai khoan chua co passkey nao" })),
        )
            .into_response();
    }

    match st.webauthn.start_passkey_authentication(&user.passkeys) {
        Ok((rcr, auth_state)) => {
            st.auth_states.insert(username.clone(), auth_state);
            println!("[AUTH START] user='{username}'");
            (StatusCode::OK, Json(rcr)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("start_passkey_authentication loi: {e}") })),
        )
            .into_response(),
    }
}

async fn finish_login(
    State(state): State<SharedState>,
    Path(username): Path<String>,
    Json(auth): Json<PublicKeyCredential>,
) -> impl IntoResponse {
    let username = username.trim().to_ascii_lowercase();
    let mut guard = state.write().await;
    let st = &mut *guard;

    // Tiêu thụ challenge ngay lập tức để chống phát lại (Replay Attack)
    let Some(auth_state) = st.auth_states.remove(&username) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Khong tim thay challenge dang nhap (hoac da duoc su dung)" })),
        )
            .into_response();
    };

    // Xác minh origin, rp_id, chữ ký khóa công khai và kiểm tra sign_count (counter chống clone)
    match st.webauthn.finish_passkey_authentication(&auth, &auth_state) {
        Ok(auth_result) => {
            let mut updated_flag = false;
            if let Some(user) = st.users.get_mut(&username) {
                for pk in user.passkeys.iter_mut() {
                    if let Some(changed) = pk.update_credential(&auth_result) {
                        updated_flag = changed;
                        break;
                    }
                }
            }

            let counter = auth_result.counter();
            let user_verified = auth_result.user_verified();
            println!(
                "[AUTH OK] user='{username}' | counter={counter} | updated={updated_flag} | uv={user_verified}"
            );

            (
                StatusCode::OK,
                Json(json!({
                    "status": "authenticated",
                    "username": username,
                    "sign_count": counter,
                    "credential_updated": updated_flag,
                    "user_verified": user_verified,
                    "credential_id": auth_result.cred_id()
                })),
            )
                .into_response()
        }
        Err(e) => {
            eprintln!("[AUTH FAIL] user='{username}': {e}");
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": format!("Xac thuc Passkey that bai: {e}") })),
            )
                .into_response()
        }
    }
}

// Endpoint kiểm tra danh sách tài khoản và credential đã đăng ký
async fn list_users(State(state): State<SharedState>) -> impl IntoResponse {
    let st = state.read().await;
    let items: Vec<_> = st
        .users
        .iter()
        .map(|(name, rec)| {
            json!({
                "username": name,
                "user_id": rec.user_id.to_string(),
                "passkey_count": rec.passkeys.len(),
                "credential_ids": rec.passkeys.iter().map(|p| p.cred_id()).collect::<Vec<_>>()
            })
        })
        .collect();
    Json(json!({ "users": items }))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let port: u16 = env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(18090);

    // WebAuthn yêu cầu rp_id khớp domain (localhost được trình duyệt xem là Secure Context)
    let rp_id = "localhost";
    let rp_origin = Url::parse(&format!("http://localhost:{port}"))?;
    let webauthn = WebauthnBuilder::new(rp_id, &rp_origin)?
        .rp_name("RustSec FIDO2 Passkey Lab")
        .build()?;

    let shared_state = Arc::new(RwLock::new(AppState {
        webauthn,
        users: HashMap::new(),
        reg_states: HashMap::new(),
        auth_states: HashMap::new(),
    }));

    let app = Router::new()
        .route("/", get(index_page))
        .route("/api/users", get(list_users))
        .route("/api/register/start/:username", post(start_register))
        .route("/api/register/finish/:username", post(finish_register))
        .route("/api/login/start/:username", post(start_login))
        .route("/api/login/finish/:username", post(finish_login))
        .with_state(shared_state);

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = TcpListener::bind(addr).await?;
    println!("[FIDO2 PASSKEY LAB] Dang lang nghe tai http://localhost:{port}");
    println!("  Mo trinh duyet tai http://localhost:{port} (khong dung 127.0.0.1)\n");

    axum::serve(listener, app).await?;
    Ok(())
}
