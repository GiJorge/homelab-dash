mod monitor;
mod network;
mod routes;
mod state;

use axum::{
    routing::{get, put},
    Router,
};
use monitor::start_status_monitor;
use routes::{
    create_app, delete_app, ensure_schema, get_apps, reorder_apps, static_handler, update_app,
    ws_handler,
};
use rusqlite::Connection;
use state::{AppState, SharedState, StatusUpdate};
use std::{
    collections::HashMap,
    fs,
    sync::{Arc, Mutex, RwLock},
};
use tokio::sync::{broadcast, mpsc};
use tower_http::cors::{Any, CorsLayer};

#[tokio::main]
async fn main() {
    fs::create_dir_all("data").expect("failed to create data directory");

    let conn = Connection::open("data/dashboard.db").expect("failed to open sqlite db");
    ensure_schema(&conn).expect("failed to initialize apps schema");

    let (ws_tx, _) = broadcast::channel::<Vec<StatusUpdate>>(256);
    let (check_tx, check_rx) = mpsc::channel(100);

    let state: SharedState = Arc::new(AppState {
        db: Mutex::new(conn),
        status_map: RwLock::new(HashMap::new()),
        dns_cache: RwLock::new(HashMap::new()),
        ws_tx,
        check_tx,
    });

    tokio::spawn(start_status_monitor(Arc::clone(&state), check_rx));

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = Router::new()
        .route("/api/apps", get(get_apps).post(create_app))
        .route("/api/apps/reorder", put(reorder_apps))
        .route("/api/apps/:id", put(update_app).delete(delete_app))
        .route("/ws", get(ws_handler))
        .fallback(get(static_handler))
        .layer(cors)
        .with_state(state);

    let addr = "0.0.0.0:10000";
    println!("Server starting on http://{}", addr);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("failed to bind port 10000");
    axum::serve(listener, app).await.expect("server error");
}