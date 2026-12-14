use crate::{
    network::check_liveness_with_metrics,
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
    latency_ms: None,
    detail: String::new(),
    resolved_ip: None,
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

// fn spawn_app_loop(
//     state: &SharedState,
//     active_tasks: &mut HashMap<i64, JoinHandle<()>>,
//     app: AppLink,
// ) {
//     let app_id = app.id;
//     if let Some(old_handle) = active_tasks.remove(&app_id) {
//         old_handle.abort();
//     }

//     let state_clone = Arc::clone(state);
//     let handle = tokio::spawn(async move {
//         perform_single_check(&state_clone, &app).await;

//         let mut interval = tokio::time::interval(Duration::from_secs(5));
//         interval.tick().await;
//         loop {
//             interval.tick().await;
//             perform_single_check(&state_clone, &app).await;
//         }
//     });

//     active_tasks.insert(app_id, handle);
// }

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

      loop {
    let mut waited = 0u64;
    let target_wait = if state_clone.ws_tx.receiver_count() > 0 {
        5
    } else {
        240
    };

    while waited < target_wait {
        let step = if state_clone.ws_tx.receiver_count() > 0 {
            // If a watcher just connected during a long idle sleep, switch to 5s cadence
            if waited >= 5 {
                break;
            }
            1
        } else {
            2
        };
        let actual_step = step.min(target_wait - waited);
        tokio::time::sleep(Duration::from_secs(actual_step)).await;
        waited += actual_step;
    }

    perform_single_check(&state_clone, &app).await;
}
    });

    active_tasks.insert(app_id, handle);
}

async fn perform_single_check(state: &SharedState, app: &AppLink) {
    let (mut new_status, mut latency_ms, mut detail, mut resolved_ip) =
        check_liveness_with_metrics(state, &app.url).await;

    if new_status == "offline" {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let (retry_status, retry_latency, retry_detail, retry_ip) =
            check_liveness_with_metrics(state, &app.url).await;
        if retry_status == "online" {
            new_status = "online";
            latency_ms = retry_latency;
            detail = retry_detail;
            resolved_ip = retry_ip;
        } else {
            latency_ms = None;
            detail = retry_detail;
            resolved_ip = retry_ip;
        }
    }

    let (status_changed, any_changed) = {
        let mut lock = state.status_map.write().unwrap();
        let prev = lock.get(&app.id).cloned();
        let next = (
            new_status.to_string(),
            latency_ms,
            detail.clone(),
            resolved_ip.clone(),
        );
        let (st_chg, any_chg) = match prev {
            Some((prev_status, prev_latency, prev_detail, prev_ip)) => (
                prev_status != next.0,
                prev_status != next.0
                    || prev_latency != next.1
                    || prev_detail != next.2
                    || prev_ip != next.3,
            ),
            None => (true, true),
        };
        lock.insert(app.id, next);
        (st_chg, any_chg)
    };

    if status_changed {
        if new_status == "offline" {
            let target_label = match &resolved_ip {
                Some(ip) => format!("{} [{}]", app.url, ip),
                None => app.url.clone(),
            };
            println!(
                "🔴 [OFFLINE]   {:<20} | {} ({})",
                app.name, target_label, detail
            );
        } else {
            let ms_text = latency_ms
                .map(|ms| format!("{}ms", ms))
                .unwrap_or_else(|| "n/a".to_string());
            println!(
                "🟢 [RECOVERED] {:<18} | {} is ONLINE ({}, {})",
                app.name, app.url, detail, ms_text
            );
        }
    }

    if any_changed {
        let _ = state.ws_tx.send(vec![StatusUpdate {
            id: app.id,
            status: new_status.to_string(),
            latency_ms,
            detail,
            resolved_ip,
        }]);
    }
}