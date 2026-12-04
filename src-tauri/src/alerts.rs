//! Desktop alerts for **Inbox** (docs/ROUTINE-INBOX-PLAN.md, Phase 3): a
//! sweep every few seconds while the app runs (see [`flow_app::alerts`]),
//! a notification for each new item whose kind is turned on, and a click
//! on one opens its Inbox row, or its run once it's settled.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flow_app::Db;
use flow_app::alerts::{Alerts, InboxAlert, Sweep};
use flow_app::routines::Routines;
use tauri::{Emitter, Manager};
use tauri_plugin_notification::{NotificationExt, PermissionState};

/// How often the desktop looks for new items. The runner is another
/// process and pushes nothing.
const SWEEP_EVERY: Duration = Duration::from_secs(10);

/// Starts sweeping, and listens for clicks on the notifications it shows.
pub fn watch<R: tauri::Runtime>(app: &tauri::AppHandle<R>, db: Db, routines: Routines) {
    let alerts = Alerts::new(db);
    // Shown notifications by id, to know what a click is about.
    let shown: Arc<Mutex<HashMap<i32, InboxAlert>>> = Arc::default();
    {
        let app = app.clone();
        let alerts = alerts.clone();
        let shown = shown.clone();
        let _ = app.clone().notification().on_action(move |action| {
            if action.action_id() == "dismiss" {
                return;
            }
            let Some(alert) = action
                .notification()
                .and_then(|n| shown.lock().ok()?.get(&n.id()).cloned())
            else {
                return;
            };
            let (app, alerts) = (app.clone(), alerts.clone());
            tauri::async_runtime::spawn(async move {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.unminimize();
                    let _ = window.show();
                    let _ = window.set_focus();
                }
                match alerts
                    .target(&alert.kind, &alert.items[0], flow_nodes::now_ms())
                    .await
                {
                    Ok(target) => {
                        let _ = app.emit("inbox-open", target);
                    }
                    Err(e) => eprintln!("couldn't open the alert: {e}"),
                }
            });
        });
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let next_id = AtomicI32::new(1);
        let mut sweep = Sweep::Launch;
        loop {
            let settings = routines.settings();
            match alerts.sweep(sweep, &settings, flow_nodes::now_ms()).await {
                Ok(new) => {
                    for alert in new {
                        let id = next_id.fetch_add(1, Ordering::Relaxed);
                        let allowed = permission(&app) == "granted";
                        let shown_ok = allowed
                            && app
                                .notification()
                                .builder()
                                .id(id)
                                .title(&alert.title)
                                .body(&alert.body)
                                .show()
                                .is_ok();
                        if shown_ok && let Ok(mut map) = shown.lock() {
                            map.insert(id, alert.clone());
                        }
                        if let Err(e) = alerts.delivered(&alert, shown_ok).await {
                            eprintln!("couldn't record an alert: {e}");
                        }
                    }
                }
                Err(e) => eprintln!("couldn't look for new Inbox items: {e}"),
            }
            sweep = Sweep::Watch;
            tokio::time::sleep(SWEEP_EVERY).await;
        }
    });
}

/// Whether the system lets the app show notifications: `granted`,
/// `denied` or `prompt` (not asked yet).
pub fn permission<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> &'static str {
    match app.notification().permission_state() {
        Ok(PermissionState::Granted) => "granted",
        Ok(PermissionState::Denied) => "denied",
        _ => "prompt",
    }
}

/// Asks for permission if it hasn't been asked; returns the answer.
pub fn request<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> &'static str {
    let _ = app.notification().request_permission();
    permission(app)
}
