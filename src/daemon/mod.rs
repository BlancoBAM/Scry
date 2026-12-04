use crate::core::ipc::{
    runtime_dir, socket_path, DaemonRequest, DaemonResponse, SessionStatus, SessionSummary,
};
use crate::core::{
    generate_token, sanitize_session_name, AccessScope, AppConfig, AuthMode, CredentialsStore,
    NetworkManager, PersistenceMode, SecurityMode, SessionKind, TlsManager,
};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, Form, Path, Query, State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Router,
};
use axum_server::tls_rustls::RustlsConfig;
use chrono::Utc;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::{broadcast, RwLock};
use tracing::{error, info, warn};

const MAX_SCROLLBACK_BYTES: usize = 128 * 1024;
const MAX_LOGIN_ATTEMPTS: u32 = 5;
const LOCKOUT_SECS: u64 = 60;

struct PtySession {
    name: String,
    kind: SessionKind,
    command: String,
    persistence: PersistenceMode,
    read_only_default: bool,
    status: Arc<Mutex<SessionStatus>>,
    created_at: String,
    last_activity: Arc<Mutex<String>>,
    client_count: Arc<AtomicUsize>,
    scrollback: Arc<Mutex<VecDeque<u8>>>,
    output_tx: broadcast::Sender<Vec<u8>>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    stop_flag: Arc<AtomicBool>,
}

impl PtySession {
    fn summary(&self, observer_token: Option<String>) -> SessionSummary {
        SessionSummary {
            name: self.name.clone(),
            kind: self.kind,
            command: self.command.clone(),
            status: *self.status.lock().unwrap(),
            persistence: self.persistence,
            read_only_default: self.read_only_default,
            client_count: self.client_count.load(Ordering::Relaxed),
            created_at: self.created_at.clone(),
            last_activity: self.last_activity.lock().unwrap().clone(),
            observer_token,
        }
    }

    fn kill(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        *self.status.lock().unwrap() = SessionStatus::Stopped;
    }
}

#[derive(Clone)]
struct AuthCookieSession {
    read_only: bool,
    epoch: u64,
    created: Instant,
}

#[derive(Clone)]
struct DaemonState {
    config: Arc<RwLock<AppConfig>>,
    creds: Arc<RwLock<CredentialsStore>>,
    sessions: Arc<RwLock<HashMap<String, Arc<PtySession>>>>,
    auth_cookies: Arc<RwLock<HashMap<String, AuthCookieSession>>>,
    login_attempts: Arc<Mutex<HashMap<IpAddr, (u32, Instant)>>>,
    https_active: Arc<AtomicBool>,
    shutdown_tx: broadcast::Sender<()>,
}

pub fn run_daemon() -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    // Ensure rustls ring crypto provider is installed
    let _ = rustls::crypto::ring::default_provider().install_default();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    rt.block_on(async move {
        if let Err(e) = daemon_main().await {
            error!("Scry daemon fatal error: {}", e);
        }
    });

    Ok(())
}

async fn daemon_main() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = AppConfig::load();
    config.enforce_invariants();
    let creds = CredentialsStore::load();

    let (shutdown_tx, _) = broadcast::channel::<()>(4);
    let state = DaemonState {
        config: Arc::new(RwLock::new(config.clone())),
        creds: Arc::new(RwLock::new(creds)),
        sessions: Arc::new(RwLock::new(HashMap::new())),
        auth_cookies: Arc::new(RwLock::new(HashMap::new())),
        login_attempts: Arc::new(Mutex::new(HashMap::new())),
        https_active: Arc::new(AtomicBool::new(false)),
        shutdown_tx: shutdown_tx.clone(),
    };

    // Spawn default session on daemon startup if configured
    if let Err(e) = spawn_session(
        &state,
        config.session_name.clone(),
        config.session_kind,
        config.custom_command.clone(),
        config.persistence_mode,
        config.read_only_default,
    )
    .await
    {
        warn!("Failed to pre-start default session: {}", e);
    }

    // Start Unix socket IPC server
    let ipc_state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = run_ipc_server(ipc_state).await {
            error!("IPC server error: {}", e);
        }
    });

    // Determine bind address and TLS configuration
    let bind_ip: [u8; 4] = match config.access_scope {
        AccessScope::Localhost | AccessScope::Internet => [127, 0, 0, 1],
        AccessScope::LocalNetwork => [0, 0, 0, 0],
    };
    let addr = SocketAddr::from((bind_ip, config.port));

    let app = Router::new()
        .route("/", get(handle_root))
        .route("/s/{name}", get(handle_session_page))
        .route("/api/login", post(handle_login))
        .route("/api/logout", post(handle_logout))
        .route("/ws/{name}", get(handle_ws))
        .route("/assets/xterm.min.js", get(serve_xterm_js))
        .route("/assets/xterm.css", get(serve_xterm_css))
        .route("/assets/addon-fit.min.js", get(serve_addon_fit_js))
        .with_state(state.clone())
        .into_make_service_with_connect_info::<SocketAddr>();

    let use_tls = match config.security_mode {
        SecurityMode::LocalHttps | SecurityMode::ExistingCert => true,
        SecurityMode::Automatic => false, // Internet uses Tailscale Funnel TLS; LAN uses HTTP unless LocalHttps selected
    };

    let mut shutdown_rx = shutdown_tx.subscribe();

    if use_tls {
        let cert_pair = match config.security_mode {
            SecurityMode::ExistingCert => {
                if let Err(e) =
                    TlsManager::validate_custom_cert(&config.custom_cert_path, &config.custom_key_path)
                {
                    return Err(e.into());
                }
                (
                    std::path::PathBuf::from(config.custom_cert_path.trim()),
                    std::path::PathBuf::from(config.custom_key_path.trim()),
                )
            }
            _ => {
                let mdns = NetworkManager::get_mdns_hostname();
                let lan_ip = NetworkManager::get_lan_ip();
                let custom = if config.custom_hostname.trim().is_empty() {
                    None
                } else {
                    Some(config.custom_hostname.as_str())
                };
                TlsManager::ensure_local_certificate(&mdns, lan_ip.as_deref(), custom)?
            }
        };

        let tls_config = RustlsConfig::from_pem_file(&cert_pair.0, &cert_pair.1).await?;
        state.https_active.store(true, Ordering::Relaxed);
        info!("Scry daemon listening with HTTPS on {}", addr);

        let handle = axum_server::Handle::new();
        let h_clone = handle.clone();
        tokio::spawn(async move {
            let _ = shutdown_rx.recv().await;
            h_clone.graceful_shutdown(Some(Duration::from_secs(3)));
        });

        axum_server::bind_rustls(addr, tls_config)
            .handle(handle)
            .serve(app)
            .await?;
    } else {
        info!("Scry daemon listening with HTTP on {}", addr);
        let listener = tokio::net::TcpListener::bind(addr).await?;
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.recv().await;
            })
            .await?;
    }

    // Cleanup all PTY sessions on exit
    let sessions = state.sessions.read().await;
    for sess in sessions.values() {
        sess.kill();
    }
    let _ = fs::remove_file(socket_path());

    Ok(())
}

async fn run_ipc_server(state: DaemonState) -> Result<(), Box<dyn std::error::Error>> {
    let dir = runtime_dir();
    fs::create_dir_all(&dir)?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));

    let sock = socket_path();
    if sock.exists() {
        let _ = fs::remove_file(&sock);
    }

    let listener = UnixListener::bind(&sock)?;
    let _ = fs::set_permissions(&sock, fs::Permissions::from_mode(0o600));
    info!("Scry IPC socket listening at {}", sock.display());

    loop {
        let (stream, _) = listener.accept().await?;
        let st = state.clone();
        tokio::spawn(async move {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.is_ok() && !line.trim().is_empty() {
                let resp = match serde_json::from_str::<DaemonRequest>(line.trim()) {
                    Ok(req) => handle_ipc_request(&st, req).await,
                    Err(e) => DaemonResponse::Error {
                        message: format!("Invalid request: {}", e),
                    },
                };
                if let Ok(mut out) = serde_json::to_string(&resp) {
                    out.push('\n');
                    let _ = write_half.write_all(out.as_bytes()).await;
                }
            }
        });
    }
}

async fn handle_ipc_request(state: &DaemonState, req: DaemonRequest) -> DaemonResponse {
    match req {
        DaemonRequest::Ping | DaemonRequest::Status => {
            let cfg = state.config.read().await;
            let count = state.sessions.read().await.len();
            DaemonResponse::Pong {
                version: env!("CARGO_PKG_VERSION").to_string(),
                port: cfg.port,
                https_active: state.https_active.load(Ordering::Relaxed),
                session_count: count,
            }
        }
        DaemonRequest::ListSessions => {
            let sessions = state.sessions.read().await;
            let creds = state.creds.read().await;
            let mut list: Vec<SessionSummary> = sessions
                .values()
                .map(|s| s.summary(creds.observer_tokens.get(&s.name).cloned()))
                .collect();
            list.sort_by(|a, b| a.name.cmp(&b.name));
            DaemonResponse::Sessions { sessions: list }
        }
        DaemonRequest::CreateSession {
            name,
            kind,
            custom_command,
            persistence,
            read_only_default,
        } => {
            match spawn_session(state, name, kind, custom_command, persistence, read_only_default)
                .await
            {
                Ok(n) => DaemonResponse::Ok {
                    message: format!("Session '{}' started.", n),
                },
                Err(e) => DaemonResponse::Error { message: e },
            }
        }
        DaemonRequest::StopSession { name } => {
            let sessions = state.sessions.read().await;
            if let Some(sess) = sessions.get(&name) {
                sess.kill();
                DaemonResponse::Ok {
                    message: format!("Session '{}' stopped.", name),
                }
            } else {
                DaemonResponse::Error {
                    message: format!("Session '{}' not found.", name),
                }
            }
        }
        DaemonRequest::RestartSession { name } => {
            let old_info = {
                let mut sessions = state.sessions.write().await;
                sessions.remove(&name).map(|s| {
                    s.kill();
                    (s.kind, s.command.clone(), s.persistence, s.read_only_default)
                })
            };
            if let Some((kind, cmd, persistence, ro)) = old_info {
                match spawn_session(state, name.clone(), kind, cmd, persistence, ro).await {
                    Ok(_) => DaemonResponse::Ok {
                        message: format!("Session '{}' restarted.", name),
                    },
                    Err(e) => DaemonResponse::Error { message: e },
                }
            } else {
                DaemonResponse::Error {
                    message: format!("Session '{}' not found.", name),
                }
            }
        }
        DaemonRequest::DeleteSession { name } => {
            let mut sessions = state.sessions.write().await;
            if let Some(sess) = sessions.remove(&name) {
                sess.kill();
            }
            let mut creds = state.creds.write().await;
            let _ = creds.revoke_observer_token(&name);
            DaemonResponse::Ok {
                message: format!("Session '{}' deleted.", name),
            }
        }
        DaemonRequest::ReloadConfig => {
            let mut cfg = AppConfig::load();
            cfg.enforce_invariants();
            *state.config.write().await = cfg;
            *state.creds.write().await = CredentialsStore::load();
            DaemonResponse::Ok {
                message: "Configuration reloaded.".to_string(),
            }
        }
        DaemonRequest::GenerateObserverToken { name } => {
            let mut creds = state.creds.write().await;
            match creds.generate_observer_token(&name) {
                Ok(token) => DaemonResponse::ObserverToken { name, token },
                Err(e) => DaemonResponse::Error {
                    message: format!("Failed to generate observer token: {}", e),
                },
            }
        }
        DaemonRequest::RevokeObserverToken { name } => {
            let mut creds = state.creds.write().await;
            let _ = creds.revoke_observer_token(&name);
            DaemonResponse::Ok {
                message: format!("Observer token revoked for '{}'.", name),
            }
        }
        DaemonRequest::RevokeAllAccess => {
            {
                let mut creds = state.creds.write().await;
                let _ = creds.revoke_all_sessions();
            }
            state.auth_cookies.write().await.clear();
            DaemonResponse::Ok {
                message: "All web access credentials revoked.".to_string(),
            }
        }
        DaemonRequest::Shutdown => {
            let _ = state.shutdown_tx.send(());
            DaemonResponse::Ok {
                message: "Shutting down daemon.".to_string(),
            }
        }
    }
}

async fn spawn_session(
    state: &DaemonState,
    raw_name: String,
    kind: SessionKind,
    custom_command: String,
    persistence: PersistenceMode,
    read_only_default: bool,
) -> Result<String, String> {
    let name = sanitize_session_name(&raw_name);
    if name.is_empty() {
        return Err("Invalid session name.".to_string());
    }

    {
        let sessions = state.sessions.read().await;
        if let Some(existing) = sessions.get(&name) {
            if *existing.status.lock().unwrap() == SessionStatus::Running {
                return Ok(name);
            }
        }
    }

    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| format!("Failed to allocate PTY: {}", e))?;

    let (program, args, display_cmd) = resolve_command(kind, &name, &custom_command);
    let mut cmd = CommandBuilder::new(&program);
    for a in &args {
        cmd.arg(a);
    }
    if let Ok(home) = std::env::var("HOME") {
        cmd.cwd(home);
    }
    cmd.env("TERM", "xterm-256color");

    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("Failed to spawn '{}': {}", display_cmd, e))?;
    drop(pair.slave);

    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("Failed to clone PTY reader: {}", e))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("Failed to take PTY writer: {}", e))?;

    let (output_tx, _) = broadcast::channel::<Vec<u8>>(256);
    let scrollback = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_SCROLLBACK_BYTES)));
    let status = Arc::new(Mutex::new(SessionStatus::Running));
    let now_str = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let last_activity = Arc::new(Mutex::new(now_str.clone()));
    let stop_flag = Arc::new(AtomicBool::new(false));

    let sb_clone = scrollback.clone();
    let tx_clone = output_tx.clone();
    let status_clone = status.clone();
    let activity_clone = last_activity.clone();
    let stop_clone = stop_flag.clone();

    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            if stop_clone.load(Ordering::Relaxed) {
                break;
            }
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = buf[..n].to_vec();
                    {
                        let mut sb = sb_clone.lock().unwrap();
                        for &b in &chunk {
                            if sb.len() >= MAX_SCROLLBACK_BYTES {
                                sb.pop_front();
                            }
                            sb.push_back(b);
                        }
                    }
                    *activity_clone.lock().unwrap() =
                        Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
                    let _ = tx_clone.send(chunk);
                }
                Err(_) => break,
            }
        }
        let mut st = status_clone.lock().unwrap();
        if *st == SessionStatus::Running {
            *st = SessionStatus::Exited;
        }
    });

    let session = Arc::new(PtySession {
        name: name.clone(),
        kind,
        command: display_cmd,
        persistence,
        read_only_default,
        status,
        created_at: now_str,
        last_activity,
        client_count: Arc::new(AtomicUsize::new(0)),
        scrollback,
        output_tx,
        master: Arc::new(Mutex::new(pair.master)),
        writer: Arc::new(Mutex::new(writer)),
        child: Arc::new(Mutex::new(child)),
        stop_flag,
    });

    state.sessions.write().await.insert(name.clone(), session);
    Ok(name)
}

fn resolve_command(kind: SessionKind, session_name: &str, custom_command: &str) -> (String, Vec<String>, String) {
    let default_shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
    match kind {
        SessionKind::Shell => (default_shell.clone(), Vec::new(), default_shell),
        SessionKind::Workspace => {
            if let Some(zellij) = NetworkManager::find_zellij() {
                let z = zellij.to_string_lossy().to_string();
                let args = vec!["attach".to_string(), "-c".to_string(), session_name.to_string()];
                return (z.clone(), args, format!("zellij attach -c {}", session_name));
            }
            (default_shell.clone(), Vec::new(), default_shell)
        }
        SessionKind::Command => {
            let parts = split_command_args(custom_command.trim());
            if let Some((prog, rest)) = parts.split_first() {
                (prog.clone(), rest.to_vec(), custom_command.trim().to_string())
            } else {
                (default_shell.clone(), Vec::new(), default_shell)
            }
        }
    }
}

fn split_command_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    for ch in input.chars() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            c if c.is_whitespace() && !in_single && !in_double => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

#[derive(Deserialize)]
struct SessionQuery {
    observer: Option<String>,
}

#[derive(Deserialize)]
struct LoginForm {
    session: String,
    secret: String,
}

async fn handle_root(State(state): State<DaemonState>, headers: HeaderMap) -> Response {
    let cfg = state.config.read().await;
    let default_sess = cfg.session_name.clone();
    drop(cfg);

    if check_cookie_auth(&state, &headers).await.is_some()
        || is_no_auth_allowed(&state).await
    {
        return Redirect::to(&format!("/s/{}", default_sess)).into_response();
    }

    let auth_label = auth_mode_label(&state).await;
    Html(crate::web::login_html(&default_sess, &auth_label, None)).into_response()
}

async fn handle_session_page(
    State(state): State<DaemonState>,
    Path(name): Path<String>,
    Query(query): Query<SessionQuery>,
    headers: HeaderMap,
) -> Response {
    let clean = sanitize_session_name(&name);
    if clean.is_empty() {
        return (StatusCode::BAD_REQUEST, "Invalid session name").into_response();
    }

    // Check observer token in query
    if let Some(ref obs) = query.observer {
        let creds = state.creds.read().await;
        if creds.observer_tokens.get(&clean).map(|t| t == obs).unwrap_or(false) {
            return Html(crate::web::terminal_html(&clean, true, Some(obs))).into_response();
        }
    }

    // Check cookie or localhost no-auth
    if let Some(auth) = check_cookie_auth(&state, &headers).await {
        let sessions = state.sessions.read().await;
        let ro = auth.read_only
            || sessions
                .get(&clean)
                .map(|s| s.read_only_default)
                .unwrap_or(false);
        return Html(crate::web::terminal_html(&clean, ro, None)).into_response();
    }

    if is_no_auth_allowed(&state).await {
        let sessions = state.sessions.read().await;
        let ro = sessions
            .get(&clean)
            .map(|s| s.read_only_default)
            .unwrap_or(false);
        return Html(crate::web::terminal_html(&clean, ro, None)).into_response();
    }

    let auth_label = auth_mode_label(&state).await;
    Html(crate::web::login_html(&clean, &auth_label, None)).into_response()
}

async fn handle_login(
    State(state): State<DaemonState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Form(form): Form<LoginForm>,
) -> Response {
    let ip = addr.ip();
    let clean_session = sanitize_session_name(&form.session);
    let auth_label = auth_mode_label(&state).await;

    // Rate-limit check
    {
        let mut attempts = state.login_attempts.lock().unwrap();
        if let Some((count, first_at)) = attempts.get(&ip).cloned() {
            if first_at.elapsed() < Duration::from_secs(LOCKOUT_SECS) {
                if count >= MAX_LOGIN_ATTEMPTS {
                    return (
                        StatusCode::TOO_MANY_REQUESTS,
                        Html(crate::web::login_html(
                            &clean_session,
                            &auth_label,
                            Some("Too many failed attempts. Please wait 60 seconds."),
                        )),
                    )
                        .into_response();
                }
            } else {
                attempts.remove(&ip);
            }
        }
    }

    let (valid, read_only, epoch) = {
        let creds = state.creds.read().await;
        if creds.verify_password(&form.secret) {
            (true, false, creds.revocation_epoch)
        } else if creds
            .observer_tokens
            .get(&clean_session)
            .map(|t| t == form.secret.trim())
            .unwrap_or(false)
        {
            (true, true, creds.revocation_epoch)
        } else {
            (false, false, creds.revocation_epoch)
        }
    };

    if !valid {
        let mut attempts = state.login_attempts.lock().unwrap();
        let entry = attempts.entry(ip).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= Duration::from_secs(LOCKOUT_SECS) {
            *entry = (1, Instant::now());
        } else {
            entry.0 += 1;
        }
        return (
            StatusCode::UNAUTHORIZED,
            Html(crate::web::login_html(
                &clean_session,
                &auth_label,
                Some("Invalid password, PIN, or observer code."),
            )),
        )
            .into_response();
    }

    // Clear failed attempts on success
    state.login_attempts.lock().unwrap().remove(&ip);

    let token = generate_token(32);
    state.auth_cookies.write().await.insert(
        token.clone(),
        AuthCookieSession {
            read_only,
            epoch,
            created: Instant::now(),
        },
    );

    let secure_flag = if state.https_active.load(Ordering::Relaxed) {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!(
        "scry_auth={}; Path=/; HttpOnly; SameSite=Strict; Max-Age=86400{}",
        token, secure_flag
    );

    let mut resp = Redirect::to(&format!("/s/{}", clean_session)).into_response();
    if let Ok(val) = cookie.parse() {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

async fn handle_logout(State(state): State<DaemonState>, headers: HeaderMap) -> Response {
    if let Some(tok) = extract_cookie(&headers, "scry_auth") {
        state.auth_cookies.write().await.remove(&tok);
    }
    let mut resp = Redirect::to("/").into_response();
    if let Ok(val) = "scry_auth=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0".parse() {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

async fn handle_ws(
    ws: WebSocketUpgrade,
    State(state): State<DaemonState>,
    Path(name): Path<String>,
    Query(query): Query<SessionQuery>,
    headers: HeaderMap,
) -> Response {
    let clean = sanitize_session_name(&name);
    let mut authorized = false;
    let mut read_only = false;

    if let Some(ref obs) = query.observer {
        let creds = state.creds.read().await;
        if creds.observer_tokens.get(&clean).map(|t| t == obs).unwrap_or(false) {
            authorized = true;
            read_only = true;
        }
    }

    if !authorized {
        if let Some(auth) = check_cookie_auth(&state, &headers).await {
            authorized = true;
            read_only = auth.read_only;
        } else if is_no_auth_allowed(&state).await {
            authorized = true;
        }
    }

    if !authorized {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }

    let session_opt = state.sessions.read().await.get(&clean).cloned();
    let Some(session) = session_opt else {
        return (StatusCode::NOT_FOUND, "Session not found").into_response();
    };

    if session.read_only_default {
        read_only = true;
    }

    ws.on_upgrade(move |socket| handle_ws_socket(socket, state, session, read_only))
}

async fn handle_ws_socket(
    mut socket: WebSocket,
    state: DaemonState,
    session: Arc<PtySession>,
    read_only: bool,
) {
    session.client_count.fetch_add(1, Ordering::Relaxed);

    // Send buffered scrollback
    let initial_bytes: Vec<u8> = {
        let sb = session.scrollback.lock().unwrap();
        sb.iter().copied().collect()
    };
    if !initial_bytes.is_empty() {
        let _ = socket.send(Message::Binary(initial_bytes.into())).await;
    }

    let mut rx = session.output_tx.subscribe();

    loop {
        tokio::select! {
            res = rx.recv() => {
                match res {
                    Ok(chunk) => {
                        if socket.send(Message::Binary(chunk.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Text(txt))) => {
                        if read_only {
                            continue;
                        }
                        // Check for resize JSON
                        if txt.starts_with('{') {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                                if v.get("type").and_then(|t| t.as_str()) == Some("resize") {
                                    let cols = v.get("cols").and_then(|c| c.as_u64()).unwrap_or(80) as u16;
                                    let rows = v.get("rows").and_then(|r| r.as_u64()).unwrap_or(24) as u16;
                                    if let Ok(master) = session.master.lock() {
                                        let _ = master.resize(PtySize {
                                            rows: rows.max(1),
                                            cols: cols.max(1),
                                            pixel_width: 0,
                                            pixel_height: 0,
                                        });
                                    }
                                    continue;
                                }
                            }
                        }
                        if let Ok(mut w) = session.writer.lock() {
                            let _ = w.write_all(txt.as_bytes());
                            let _ = w.flush();
                        }
                    }
                    Some(Ok(Message::Binary(bin))) => {
                        if read_only {
                            continue;
                        }
                        if let Ok(mut w) = session.writer.lock() {
                            let _ = w.write_all(&bin);
                            let _ = w.flush();
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    _ => {}
                }
            }
        }
    }

    let remaining = session.client_count.fetch_sub(1, Ordering::Relaxed) - 1;
    if remaining == 0 && session.persistence == PersistenceMode::Temporary {
        let sess_clone = session.clone();
        let st_clone = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if sess_clone.client_count.load(Ordering::Relaxed) == 0
                && sess_clone.persistence == PersistenceMode::Temporary
            {
                sess_clone.kill();
                st_clone.sessions.write().await.remove(&sess_clone.name);
            }
        });
    }
}

async fn check_cookie_auth(state: &DaemonState, headers: &HeaderMap) -> Option<AuthCookieSession> {
    let token = extract_cookie(headers, "scry_auth")?;
    let current_epoch = state.creds.read().await.revocation_epoch;
    let cookies = state.auth_cookies.read().await;
    let sess = cookies.get(&token)?;
    if sess.epoch != current_epoch || sess.created.elapsed() > Duration::from_secs(86400) {
        return None;
    }
    Some(sess.clone())
}

async fn is_no_auth_allowed(state: &DaemonState) -> bool {
    let cfg = state.config.read().await;
    cfg.access_scope == AccessScope::Localhost && cfg.auth_mode == AuthMode::None
}

async fn auth_mode_label(state: &DaemonState) -> String {
    let cfg = state.config.read().await;
    match cfg.auth_mode {
        AuthMode::Pin => "PIN".to_string(),
        _ => "Password".to_string(),
    }
}

fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

async fn serve_xterm_js() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/javascript; charset=utf-8")], crate::web::XTERM_JS)
}

async fn serve_xterm_css() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], crate::web::XTERM_CSS)
}

async fn serve_addon_fit_js() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/javascript; charset=utf-8")], crate::web::ADDON_FIT_JS)
}
