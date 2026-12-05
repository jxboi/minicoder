//! Desktop notifications for `output.notify`, behind a trait so tests and
//! headless runs don't need a window.

/// Shows a notification to the user.
pub trait Notifier: Send + Sync {
    fn notify(&self, title: &str, body: &str) -> Result<(), String>;
}

/// Drops every notification: tests, examples and runs without a desktop.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoNotifier;

impl Notifier for NoNotifier {
    fn notify(&self, _title: &str, _body: &str) -> Result<(), String> {
        Ok(())
    }
}
