//! Notification contract. The Windows toast implementation lives in `winflow-platform`.

pub trait Notifier: Send + Sync {
    fn notify(&self, title: &str, body: &str);
}
