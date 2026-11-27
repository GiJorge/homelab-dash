use crate::state::{AppLink, SharedState, StatusUpdate};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::{header, HeaderValue, StatusCode, Uri},
    response::{Html, IntoResponse, Json, Response},
};
use futures_util::{SinkExt, StreamExt};
use rusqlite::{params, Connection};
use rust_embed::Embed;
use serde::Deserialize;

#[derive(Embed)]
#[folder = "frontend/dist"]
struct FrontendAssets;

#[derive(Deserialize)]
pub struct ReorderRequest {
    pub ids: Vec<i64>,
}

pub fn configure_sqlite(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;",
    )?;
    Ok(())
}

pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    configure_sqlite(conn)?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS apps (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            url TEXT NOT NULL,
            icon TEXT NOT NULL DEFAULT '',
            sort_order INTEGER NOT NULL DEFAULT 0
        )",
        [],
    )?;

    let mut stmt = conn.prepare("PRAGMA table_info(apps)")?;
    let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let has_sort_order = cols.flatten().any(|name| name == "sort_order");
    if !has_sort_order {
        conn.execute(
            "ALTER TABLE apps ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
        conn.execute("UPDATE apps SET sort_order = id", [])?;
    }

    Ok(())
}

fn normalize_app_input(mut payload: AppLink) -> Result<AppLink, (StatusCode, String)> {
    payload.name = payload.name.trim().to_string();
    payload.url = payload.url.trim().to_string();
    payload.icon = payload.icon.trim().to_string();

    if payload.name.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "App name is required".to_string()));
    }
    if payload.url.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "App URL is required".to_string()));
    }

    Ok(payload)
}

pub async fn get_apps(
    State(state): State<SharedState>,
) -> Result<Json<Vec<AppLink>>, (StatusCode, String)> {
    let rows_data: Vec<(i64, String, String, String, i64)> = {
        let db = state.db.lock().map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database lock error".to_string(),
            )
        })?;
        let mut stmt = db
            .prepare("SELECT id, name, url, icon, sort_order FROM apps ORDER BY sort_order ASC, id ASC")
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let iter = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        let mut list = Vec::new();
        for item in iter {
            list.push(item.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?);
        }
        list
    };

    let status_lock = state.status_map.read().map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Status map lock error".to_string(),
        )
    })?;

   let apps = rows_data
    .into_iter()
    .map(|(id, name, url, icon, sort_order)| match status_lock.get(&id) {
        Some((status, latency_ms, detail, resolved_ip)) => AppLink {
            id,
            name,
            url,
            icon,
            sort_order,
            status: status.clone(),
            latency_ms: *latency_ms,
            detail: detail.clone(),
            resolved_ip: resolved_ip.clone(),
        },
        None => AppLink {
            id,
            name,
            url,
            icon,
            sort_order,
            status: "checking".to_string(),
            latency_ms: None,
            detail: String::new(),
            resolved_ip: None,
        },
    })
    .collect();

    Ok(Json(apps))
}

pub async fn create_app(
    State(state): State<SharedState>,
    Json(payload): Json<AppLink>,
) -> Result<Json<AppLink>, (StatusCode, String)> {
    let mut payload = normalize_app_input(payload)?;

    let (id, next_order) = {
        let db = state.db.lock().map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database lock error".to_string(),
            )
        })?;
        let max_order: i64 = db
            .query_row("SELECT COALESCE(MAX(sort_order), -1) FROM apps", [], |row| {
                row.get(0)
            })
            .unwrap_or(-1);
        let order = max_order + 1;

        db.execute(
            "INSERT INTO apps (name, url, icon, sort_order) VALUES (?1, ?2, ?3, ?4)",
            params![payload.name, payload.url, payload.icon, order],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        (db.last_insert_rowid(), order)
    };

    payload.id = id;
    payload.sort_order = next_order;
    payload.status = "checking".to_string();
    payload.latency_ms = None;
    payload.detail = String::new();

    let _ = state.check_tx.send(payload.clone()).await;
    Ok(Json(payload))
}

pub async fn update_app(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(payload): Json<AppLink>,
) -> Result<Json<AppLink>, (StatusCode, String)> {
    let mut payload = normalize_app_input(payload)?;

    {
        let db = state.db.lock().map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database lock error".to_string(),
            )
        })?;
        db.execute(
            "UPDATE apps SET name = ?1, url = ?2, icon = ?3 WHERE id = ?4",
            params![payload.name, payload.url, payload.icon, id],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    payload.id = id;
    payload.status = "checking".to_string();
    payload.latency_ms = None;
    payload.detail = String::new();

    let _ = state.check_tx.send(payload.clone()).await;
    Ok(Json(payload))
}

pub async fn reorder_apps(
    State(state): State<SharedState>,
    Json(payload): Json<ReorderRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    let mut db = state.db.lock().map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Database lock error".to_string(),
        )
    })?;
    let tx = db
        .transaction()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    for (idx, app_id) in payload.ids.iter().enumerate() {
        tx.execute(
            "UPDATE apps SET sort_order = ?1 WHERE id = ?2",
            params![idx as i64, app_id],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    tx.commit()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_app(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, (StatusCode, String)> {
    {
        let db = state.db.lock().map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database lock error".to_string(),
            )
        })?;
        db.execute("DELETE FROM apps WHERE id = ?1", params![id])
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    if let Ok(mut lock) = state.status_map.write() {
        lock.remove(&id);
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let target = if path.is_empty() { "index.html" } else { path };

    if let Some(content) = FrontendAssets::get(target) {
        let mime = guess_mime(target);
        let mut resp = Response::new(axum::body::Body::from(content.data.into_owned()));
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_str(mime)
                .unwrap_or(HeaderValue::from_static("application/octet-stream")),
        );
        return resp;
    }

    if let Some(index) = FrontendAssets::get("index.html") {
        return Html(index.data.into_owned()).into_response();
    }

    StatusCode::NOT_FOUND.into_response()
}

fn guess_mime(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".js") {
        "application/javascript; charset=utf-8"
    } else if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".jpg") || path.ends_with(".jpeg") {
        "image/jpeg"
    } else if path.ends_with(".json") {
        "application/json"
    } else if path.ends_with(".ico") {
        "image/x-icon"
    } else {
        "application/octet-stream"
    }
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<SharedState>,
) -> impl IntoResponse {
    ws.on_upgrade(|socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: SharedState) {
    let (mut sender, mut receiver) = socket.split();
    let mut rx = state.ws_tx.subscribe();

  let initial: Vec<StatusUpdate> = {
    let lock = state.status_map.read().unwrap();
    lock.iter()
        .map(|(&id, (status, latency_ms, detail, resolved_ip))| StatusUpdate {
            id,
            status: status.clone(),
            latency_ms: *latency_ms,
            detail: detail.clone(),
            resolved_ip: resolved_ip.clone(),
        })
        .collect()
};

    if !initial.is_empty() {
        if let Ok(msg) = serde_json::to_string(&initial) {
            if sender.send(Message::Text(msg)).await.is_err() {
                return;
            }
        }
    }

    let send_task = tokio::spawn(async move {
        while let Ok(updates) = rx.recv().await {
            if let Ok(msg) = serde_json::to_string(&updates) {
                if sender.send(Message::Text(msg)).await.is_err() {
                    break;
                }
            }
        }
    });

    let recv_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = receiver.next().await {
            if matches!(msg, Message::Close(_)) {
                break;
            }
        }
    });

    tokio::select! {
        _ = send_task => {},
        _ = recv_task => {},
    }
}