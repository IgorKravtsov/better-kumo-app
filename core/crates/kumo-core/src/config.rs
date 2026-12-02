#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KumoConfig {
    pub api_base_url: String,
    pub ws_base_url: String,
    pub sendbird_app_id: String,
    pub firebase_api_key: String,
}

impl Default for KumoConfig {
    fn default() -> Self {
        Self {
            api_base_url: "https://api.kumospace.com".into(),
            ws_base_url: "wss://ws.kumospace.com".into(),
            sendbird_app_id: "CA71E01B-3C4B-4311-A953-B3904C6D7AD9".into(),
            firebase_api_key: "AIzaSyDMr7rTdxo97qyyVQcD5iM0VVDD8yJ6mfY".into(),
        }
    }
}
