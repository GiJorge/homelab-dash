use crate::{
    network::check_liveness,
    state::{AppLink, SharedState, StatusUpdate},
};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{sync::mpsc, task::JoinHandle};

pub async fn start_status_monitor(state: SharedState, mut check_rx: mpsc::Receiver<AppLink>) {
    println!("[STATUS MONITOR] Active worker running.");
    let mut active_tasks: HashMap<i64, JoinHandle<()>> = HashMap::new();

    let initial_apps: Vec<AppLink> = {
        let db = state.db.lock().unwrap();
        let mut list = Vec::new();
        if let Ok(mut stmt) = db.prepare("SELECT id, name, url, icon, sort_order FROM apps") {
            if let Ok(iter) = stmt.query_map([], |row| {
                Ok(AppLink {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    url: row.get(2)?,
                    icon: row.get(3)?,
                    sort_order: row.get(4).unwrap_or(0),
                    status: "checking".to_string(),
                })
            }) {
                for item in iter.flatten() {
                    list.push(item);
                }
            }
        }
        list
    };

    for app in initial_apps {
        spawn_app_loop(&state, &mut active_tasks, app);
    }

    while let Some(app) = check_rx.recv().await {
        spawn_app_loop(&state, &mut active_tasks, app);
    }
}

fn spawn_app_loop(
    state: &SharedState,
    active_tasks: &mut HashMap<i64, JoinHandle<()>>,
    app: AppLink,
) {
    let app_id = app.id;
    if let Some(old_handle) = active_tasks.remove(&app_id) {
        old_handle.abort();
    }

    let state_clone = Arc::clone(state);
    let handle = tokio::spawn(async move {
        perform_single_check(&state_clone, &app).await;

        let mut interval = tokio::time::interval(Duration::from_secs(5));
        interval.tick().await;
        loop {
            interval.tick().await;
            perform_single_check(&state_clone, &app).await;
        }
    });

    active_tasks.insert(app_id, handle);
}

async fn perform_single_check(state: &SharedState, app: &AppLink) {
    let (mut new_status, mut err_msg) = check_liveness(state, &app.url).await;

    if new_status == "offline" {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let (retry_status, retry_err) = check_liveness(state, &app.url).await;
        if retry_status == "online" {
            new_status = "online";
        } else {
            err_msg = retry_err;
        }
    }

    let changed = {
        let mut lock = state.status_map.write().unwrap();
        let prev = lock.get(&app.id).cloned();
        lock.insert(app.id, new_status.to_string());
        prev.as_deref() != Some(new_status)
    };

    if changed {
        if new_status == "offline" {
            println!("🔴 [OFFLINE]   {:<20} | {} ({})", app.name, app.url, err_msg);
        } else {
            println!("🟢 [RECOVERED] {:<18} | {} is back ONLINE", app.name, app.url);
        }
        let _ = state.ws_tx.send(vec![StatusUpdate {
            id: app.id,
            status: new_status.to_string(),
        }]);
    }
}