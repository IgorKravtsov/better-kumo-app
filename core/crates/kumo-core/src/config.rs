/// Where Kumospace and the services it uses live. [`Default`] is the real Kumospace;
/// [`KumoConfig::backend`] points its API, office socket, Firebase sign-in and Sendbird at a single
/// server instead (`kumo-fake`, the end-to-end tests' stand-in for Kumospace).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KumoConfig {
    pub api_base_url: String,
    pub ws_base_url: String,
    pub sendbird_app_id: String,
    pub firebase_api_key: String,
    /// Firebase Identity Toolkit's `…/v1` base.
    pub firebase_identity_url: String,
    /// Firebase Secure Token's `…/v1/token` endpoint.
    pub firebase_token_url: String,
    /// Sendbird's REST and WebSocket hosts; `None` means the application's own
    /// (`sendbird::api_base_url`, `sendbird::ws_base_url`).
    pub sendbird_api_url: Option<String>,
    pub sendbird_ws_url: Option<String>,
}

/// `KUMO_BACKEND_URL=http://127.0.0.1:8790`: talk to that server instead of Kumospace, Firebase
/// and Sendbird (see [`KumoConfig::from_env`]). For end-to-end tests against `kumo-fake`.
pub const BACKEND_ENV: &str = "KUMO_BACKEND_URL";

impl Default for KumoConfig {
    fn default() -> Self {
        Self {
            api_base_url: "https://api.kumospace.com".into(),
            ws_base_url: "wss://ws.kumospace.com".into(),
            sendbird_app_id: "CA71E01B-3C4B-4311-A953-B3904C6D7AD9".into(),
            firebase_api_key: "AIzaSyDMr7rTdxo97qyyVQcD5iM0VVDD8yJ6mfY".into(),
            firebase_identity_url: "https://identitytoolkit.googleapis.com/v1".into(),
            firebase_token_url: "https://securetoken.googleapis.com/v1/token".into(),
            sendbird_api_url: None,
            sendbird_ws_url: None,
        }
    }
}

impl KumoConfig {
    /// Every service on one server at `base` (`http(s)://host[:port]`), laid out as `kumo-fake`
    /// serves it; `None` for anything else.
    pub fn backend(base: &str) -> Option<Self> {
        let url = url::Url::parse(base.trim()).ok()?;
        let ws = match url.scheme() {
            "http" => "ws",
            "https" => "wss",
            _ => return None,
        };
        let plain = url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && matches!(url.path(), "" | "/");
        if !plain {
            return None;
        }
        let host = url.host_str()?;
        let host = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        let http = format!("{}://{host}", url.scheme());
        let ws = format!("{ws}://{host}");
        Some(Self {
            api_base_url: format!("{http}/api"),
            ws_base_url: format!("{ws}/office"),
            firebase_identity_url: format!("{http}/identitytoolkit/v1"),
            firebase_token_url: format!("{http}/securetoken/v1/token"),
            sendbird_api_url: Some(format!("{http}/sendbird")),
            sendbird_ws_url: Some(format!("{ws}/sendbird-ws")),
            ..Self::default()
        })
    }

    /// [`Self::backend`] of `KUMO_BACKEND_URL`, else the real services. Honoured only for a
    /// loopback host and with `KUMO_DATA_DIR` set: the session and sign-in it would hand over are
    /// then a test copy's, never the real install's. The browser build always talks to the real
    /// services.
    pub fn from_env() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(base) = std::env::var(BACKEND_ENV)
            && !base.trim().is_empty()
        {
            let data_dir = std::env::var_os("KUMO_DATA_DIR").is_some_and(|d| !d.is_empty());
            match Self::test_backend(&base, data_dir) {
                Ok(config) => {
                    eprintln!("kumo: {BACKEND_ENV} set: talking to {base}, not Kumospace");
                    return config;
                }
                Err(why) => eprintln!("kumo: {BACKEND_ENV}={base} ignored: {why}"),
            }
        }
        Self::default()
    }

    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn test_backend(base: &str, data_dir: bool) -> Result<Self, &'static str> {
        let config = Self::backend(base).ok_or("not an http(s)://host[:port] URL")?;
        let loopback = url::Url::parse(base.trim())
            .ok()
            .and_then(|u| match u.host()? {
                url::Host::Domain(d) => Some(d.eq_ignore_ascii_case("localhost")),
                url::Host::Ipv4(ip) => Some(ip.is_loopback()),
                url::Host::Ipv6(ip) => Some(ip.is_loopback()),
            })
            .unwrap_or(false);
        if !loopback {
            return Err("only a server on this computer (127.0.0.1, localhost, [::1])");
        }
        if !data_dir {
            return Err("needs KUMO_DATA_DIR too, so the real session stays out of it");
        }
        Ok(config)
    }

    pub fn is_test_backend(&self) -> bool {
        self.api_base_url != Self::default().api_base_url
    }

    pub fn firebase_auth(&self, http: reqwest::Client) -> crate::FirebaseAuth {
        crate::FirebaseAuth::new(http)
            .with_hosts(&self.firebase_identity_url, &self.firebase_token_url)
    }

    pub fn sendbird_api(&self) -> String {
        self.sendbird_api_url
            .clone()
            .unwrap_or_else(|| crate::sendbird::api_base_url(&self.sendbird_app_id))
    }

    pub fn sendbird_ws(&self) -> String {
        self.sendbird_ws_url
            .clone()
            .unwrap_or_else(|| crate::sendbird::ws_base_url(&self.sendbird_app_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_the_real_kumospace() {
        let c = KumoConfig::default();
        assert!(!c.is_test_backend());
        assert_eq!(
            c.sendbird_ws(),
            "wss://ws-ca71e01b-3c4b-4311-a953-b3904c6d7ad9.sendbird.com"
        );
    }

    #[test]
    fn a_backend_puts_every_service_on_one_server() {
        let c = KumoConfig::backend("http://127.0.0.1:8790/").unwrap();
        assert!(c.is_test_backend());
        assert_eq!(c.api_base_url, "http://127.0.0.1:8790/api");
        assert_eq!(c.ws_base_url, "ws://127.0.0.1:8790/office");
        assert_eq!(
            c.firebase_identity_url,
            "http://127.0.0.1:8790/identitytoolkit/v1"
        );
        assert_eq!(
            c.firebase_token_url,
            "http://127.0.0.1:8790/securetoken/v1/token"
        );
        assert_eq!(c.sendbird_api(), "http://127.0.0.1:8790/sendbird");
        assert_eq!(c.sendbird_ws(), "ws://127.0.0.1:8790/sendbird-ws");
        assert_eq!(
            KumoConfig::backend("https://fake.example")
                .unwrap()
                .ws_base_url,
            "wss://fake.example/office"
        );
        assert_eq!(
            KumoConfig::backend("http://a").unwrap().ws_base_url,
            "ws://a/office"
        );
        for bad in [
            "ftp://x",
            "http://",
            "http://h/x",
            "http://h?y=1",
            "http://u@h",
            "h:1",
        ] {
            assert_eq!(KumoConfig::backend(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_environment_redirects_only_a_test_copy_to_this_computer() {
        let ok = |base| KumoConfig::test_backend(base, true).is_ok();
        assert!(ok("http://127.0.0.1:8790"));
        assert!(ok("http://localhost:1"));
        assert!(ok("http://[::1]:1"));
        assert!(!ok("http://10.0.0.5:8790"));
        assert!(!ok("https://fake.example"));
        assert!(!ok("http://127.0.0.1.example"));
        assert!(KumoConfig::test_backend("http://127.0.0.1:8790", false).is_err());
    }
}
