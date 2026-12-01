//! System notifications. Shown from a short-lived thread: on some systems showing one blocks.

pub fn show(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.summary(&title).body(&body).appname("Kumo");
        let _ = n.show();
    });
}
