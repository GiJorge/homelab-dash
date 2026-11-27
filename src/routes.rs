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


pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS apps (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT,
            url TEXT,
            icon TEXT,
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

pub async fn get_apps(State(state): State<SharedState>) -> Result<Json<Vec<AppLink>>, StatusCode> {
    let rows_data: Vec<(i64, String, String, String, i64)> = {
        let db = state
            .db
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let mut stmt = db
            .prepare("SELECT id, name, url, icon, sort_order FROM apps ORDER BY sort_order ASC, id ASC")
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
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
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

        let mut list = Vec::new();
        for item in iter {
            list.push(item.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?);
        }
        list
    };

    let status_lock = state
        .status_map
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let apps = rows_data
        .into_iter()
        .map(|(id, name, url, icon, sort_order)| AppLink {
            id,
            name,
            url,
            icon,
            sort_order,
            status: status_lock
                .get(&id)
                .cloned()
                .unwrap_or_else(|| "checking".to_string()),
        })
        .collect();

    Ok(Json(apps))
}

pub async fn create_app(
    State(state): State<SharedState>,
    Json(mut payload): Json<AppLink>,
) -> Result<Json<AppLink>, StatusCode> {
    let (id, next_order) = {
        let db = state
            .db
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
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
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        (db.last_insert_rowid(), order)
    };

    payload.id = id;
    payload.sort_order = next_order;
    payload.status = "checking".to_string();

    let _ = state.check_tx.send(payload.clone()).await;
    Ok(Json(payload))
}

pub async fn update_app(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(mut payload): Json<AppLink>,
) -> Result<Json<AppLink>, StatusCode> {
    {
        let db = state
            .db
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        db.execute(
            "UPDATE apps SET name = ?1, url = ?2, icon = ?3 WHERE id = ?4",
            params![payload.name, payload.url, payload.icon, id],
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }

    payload.id = id;
    payload.status = "checking".to_string();

    let _ = state.check_tx.send(payload.clone()).await;
    Ok(Json(payload))
}

pub async fn reorder_apps(
    State(state): State<SharedState>,
    Json(payload): Json<ReorderRequest>,
) -> Result<StatusCode, StatusCode> {
    let mut db = state
        .db
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let tx = db
        .transaction()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    for (idx, app_id) in payload.ids.iter().enumerate() {
        tx.execute(
            "UPDATE apps SET sort_order = ?1 WHERE id = ?2",
            params![idx as i64, app_id],
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }

    tx.commit().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_app(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, StatusCode> {
    {
        let db = state
            .db
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        db.execute("DELETE FROM apps WHERE id = ?1", params![id])
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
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
            .map(|(&id, status)| StatusUpdate {
                id,
                status: status.clone(),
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