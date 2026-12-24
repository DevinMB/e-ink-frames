use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;
use tracing_subscriber::EnvFilter;

use framehub::config::AppConfig;
use framehub::{build_router, run_self_tests, AppState};

fn run_healthcheck() -> i32 {
    let port = std::env::var("PORT").unwrap_or_else(|_| "8088".to_string());
    let addr = format!("127.0.0.1:{port}");
    let Ok(mut stream) = TcpStream::connect_timeout(
        &addr.parse().unwrap_or_else(|_| "127.0.0.1:8088".parse().unwrap()),
        Duration::from_secs(3),
    ) else {
        return 1;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let req = format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return 1;
    }
    let mut buf = [0u8; 256];
    let Ok(n) = stream.read(&mut buf) else {
        return 1;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    if head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200") {
        0
    } else {
        1
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--healthcheck") {
        std::process::exit(run_healthcheck());
    }
    if args.iter().any(|a| a == "--self-test") {
        if let Err(e) = run_self_tests().await {
            eprintln!("SELF-TEST FAILED: {e}");
            std::process::exit(1);
        }
        return;
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cfg = AppConfig::from_env();
    let state = AppState::new(cfg).expect("Failed to initialize FrameHub state");

    let build = state.cfg.app_commit.chars().take(7).collect::<String>();
    state.db.ops_add("start", "", &format!("Server started (version {build})"));

    // Upgrade photos rendered by an older image pipeline in the background, so the
    // server is serving immediately and frames pick up new renders on their next sync.
    {
        let st = state.clone();
        tokio::task::spawn_blocking(move || {
            let (ok, failed) = framehub::routes::rerender_stale_photos(&st);
            if ok + failed > 0 {
                tracing::info!("Image pipeline upgrade: re-rendered {ok} photo(s), {failed} failed");
            }
        });
    }

    // Every 5 minutes: ping admins about watched frames that have gone quiet.
    {
        let st = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(300));
            loop {
                tick.tick().await;
                framehub::routes::check_silent_frames(&st).await;
                st.db.ops_prune();
            }
        });
    }

    let app = build_router(state);

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8088);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("FrameHub Rust backend listening on http://{addr}");

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("Failed to bind TCP port");
    // Keep the peer address so password sign-in can be limited to the home network.
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .await
        .expect("Server error");
}
