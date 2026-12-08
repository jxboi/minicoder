//! **Connect Outlook**, **Connect Gmail**, and the folder and label pickers
//! (docs/EMAIL-CONNECTOR-PLAN.md). The sign-in happens in the browser;
//! these start it, wait for it (`outlook_connect_wait` serves both), and
//! list the signed-in mailbox's folders or labels.

use flow_app::mail::{GmailSetup, Mail, OutlookSetup, SignIn};
use flow_core::ConnectionStatus;
use flow_nodes::nodes::outlook::Folders;
use tauri::State;

use crate::CmdResult;

/// The client ID and permissions a sign-in will use.
#[tauri::command]
pub fn outlook_setup(mail: State<Mail>) -> OutlookSetup {
    mail.setup()
}

/// Starts a sign-in and opens Microsoft's sign-in page in the default
/// browser, which hands the answer back to a loopback port.
#[tauri::command]
pub async fn outlook_connect(
    mail: State<'_, Mail>,
    client_id: Option<String>,
    reconnect: Option<String>,
    read_text: Option<bool>,
    send_mail: Option<bool>,
) -> CmdResult<SignIn> {
    let sign_in = mail.start(
        client_id,
        reconnect,
        read_text.unwrap_or(false),
        send_mail.unwrap_or(false),
    )?;
    #[cfg(not(test))]
    open_in_browser(&sign_in.url);
    Ok(sign_in)
}

/// Opens `url` in the default browser. If that fails, the UI still shows
/// the link.
#[cfg(not(test))]
fn open_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    let _ = command.arg(url).spawn();
}

/// Waits for a sign-in to finish; returns the connections.
#[tauri::command]
pub async fn outlook_connect_wait(
    mail: State<'_, Mail>,
    id: String,
) -> CmdResult<Vec<ConnectionStatus>> {
    mail.wait(&id).await
}

/// Gives up a sign-in.
#[tauri::command]
pub fn outlook_connect_cancel(mail: State<Mail>, id: String) {
    mail.cancel(&id);
}

/// The folders of an Outlook connection.
#[tauri::command]
pub async fn outlook_folders(mail: State<'_, Mail>, connection: String) -> CmdResult<Folders> {
    mail.folders(&connection).await
}

/// The Gmail client and scopes a sign-in will use.
#[tauri::command]
pub fn gmail_setup(mail: State<Mail>) -> GmailSetup {
    mail.gmail_setup()
}

/// Starts a Gmail sign-in and opens Google's sign-in page in the default
/// browser, which hands the answer back to a loopback port.
#[tauri::command]
pub fn gmail_connect(
    mail: State<Mail>,
    client_id: Option<String>,
    client_secret: Option<String>,
    reconnect: Option<String>,
    read_text: Option<bool>,
) -> CmdResult<SignIn> {
    let sign_in = mail.start_gmail(
        client_id,
        client_secret,
        reconnect,
        read_text.unwrap_or(false),
    )?;
    #[cfg(not(test))]
    open_in_browser(&sign_in.url);
    Ok(sign_in)
}

/// The labels of a Gmail connection.
#[tauri::command]
pub async fn gmail_labels(mail: State<'_, Mail>, connection: String) -> CmdResult<Folders> {
    mail.labels(&connection).await
}
