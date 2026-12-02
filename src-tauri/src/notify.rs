//! Desktop notifications for `output.notify`, through
//! `tauri-plugin-notification`.

use tauri_plugin_notification::NotificationExt;

pub struct DesktopNotifier<R: tauri::Runtime>(pub tauri::AppHandle<R>);

impl<R: tauri::Runtime> flow_nodes::Notifier for DesktopNotifier<R> {
    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        self.0
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show()
            .map_err(|e| format!("couldn't show the notification: {e}"))
    }
}
