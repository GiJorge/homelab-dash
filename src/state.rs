use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, RwLock},
    time::Instant,
};
use tokio::sync::{broadcast, mpsc};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppLink {
    #[serde(default)]
    pub id: i64,
    pub name: String,
    pub url: String,
    pub icon: String,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default = "default_checking")]
    pub status: String,
    #[serde(default)]
    pub latency_ms: Option<u64>,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub resolved_ip: Option<String>,
}


#[derive(Clone, Debug, Serialize)]
pub struct StatusUpdate {
    pub id: i64,
    pub status: String,
    pub latency_ms: Option<u64>,
    pub detail: String,
    pub resolved_ip: Option<String>,
}
fn default_checking() -> String {
    "checking".to_string()
}
#[derive(Clone, Debug)]
pub struct DnsCacheEntry {
    pub ips: Vec<IpAddr>,
    pub expires_at: Instant,
}

pub struct AppState {
    pub db: Mutex<Connection>,
    pub status_map: RwLock<HashMap<i64, (String, Option<u64>, String, Option<String>)>>,
    pub dns_cache: RwLock<HashMap<String, DnsCacheEntry>>,
    pub ws_tx: broadcast::Sender<Vec<StatusUpdate>>,
    pub check_tx: mpsc::Sender<AppLink>,
}
pub type SharedState = Arc<AppState>;