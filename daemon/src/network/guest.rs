//! A second Wi-Fi for guests, who first see a welcome page
//!
//! Guests are on a network of their own. They only get to the internet, and
//! only once they're past that page.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use log::{info, warn};
use serde::{Deserialize, Deserializer, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;

use super::NetworkControl;
use super::devices::Device;
use super::hotspot::{check_name, check_password};

pub const GUEST: &str = "rhguest0";
pub const GUEST_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 77, 1);
/// Where the welcome page is. Guests get there from port 80. The installer
/// needs 8081 for itself.
pub const PORTAL_PORT: u16 = 8177;
const MAX_FORM: usize = 1024;
/// Makes it slow to try all codes
const WRONG_CODE_TAKES: Duration = Duration::from_secs(1);
const PAGE: &str = include_str!("welcome.html");

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub is_on: bool,
    pub name: String,
    pub password: Option<String>,
    pub message: String,
    pub code: Option<String>,
    pub limit_mins: Option<u32>,
}

/// Returns random letters or digits that are easy to tell apart.
fn random(from: &[u8], length: usize) -> String {
    use std::io::Read;

    let mut bytes = vec![0; length];
    let file = std::fs::File::open("/dev/urandom");
    if let Err(e) = file.and_then(|mut file| file.read_exact(&mut bytes)) {
        // never use a password that anybody could guess
        panic!("there are no random numbers: {e}");
    }
    let pick = |byte: &u8| from[*byte as usize % from.len()] as char;
    bytes.iter().map(pick).collect()
}

pub fn random_code() -> String {
    random(b"0123456789", 4)
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            is_on: false,
            name: "Guest Wi-Fi".to_string(),
            password: Some(random(b"abcdefghjkmnpqrstuvwxyz23456789", 10)),
            message: "Welcome! Make yourself at home.".to_string(),
            code: None,
            limit_mins: None,
        }
    }
}

impl Settings {
    pub fn check(&self) -> Result<(), String> {
        check_name(&self.name)?;
        if let Some(password) = &self.password {
            check_password(password)?;
        }
        if self.message.chars().count() > 300 {
            return Err("the message is too long".to_string());
        }
        let is_odd = |code: &String| code.trim().is_empty() || code.chars().count() > 20;
        if self.code.as_ref().is_some_and(is_odd) {
            return Err("the code is empty or too long".to_string());
        }
        if self
            .limit_mins
            .is_some_and(|mins| !(1..=10_080).contains(&mins))
        {
            return Err("the time must be a minute to a week".to_string());
        }
        Ok(())
    }

    /// For hostapd
    pub fn config(&self, channel: u8) -> String {
        let mut config = format!(
            "interface={GUEST}\ndriver=nl80211\nssid={}\ncountry_code=US\nhw_mode=g\n\
             channel={channel}\nieee80211n=1\nbeacon_int=100\ndtim_period=2\nmax_num_sta=10\n\
             ap_isolate=1\nauth_algs=1\nctrl_interface=/tmp/rhguest\n",
            self.name
        );
        if let Some(password) = &self.password {
            config += &format!(
                "wpa=2\nwpa_key_mgmt=WPA-PSK\nrsn_pairwise=CCMP\nwpa_passphrase={password}\n"
            );
        }
        config
    }
}

/// For a guest's address. It doesn't answer DNS, which we do.
pub fn dhcp_config() -> String {
    let [a, b, c, _] = GUEST_IP.octets();
    format!(
        "port=0\ninterface={GUEST}\nexcept-interface=lo\nbind-interfaces\n\
         dhcp-range={a}.{b}.{c}.10,{a}.{b}.{c}.200,255.255.255.0,1h\n\
         dhcp-option=3,{GUEST_IP}\ndhcp-option=6,{GUEST_IP}\ndhcp-authoritative\n"
    )
}

/// Tells null, which removes something, from nothing, which leaves it alone.
fn given<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

/// What to change about the guest Wi-Fi
#[derive(Clone, Default, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct GuestChange {
    pub is_on: Option<bool>,
    pub name: Option<String>,
    /// Null lets anybody join
    #[serde(default, deserialize_with = "given")]
    #[cfg_attr(feature = "apidocs", schema(value_type = Option<String>))]
    pub password: Option<Option<String>>,
    pub message: Option<String>,
    /// Null only asks for a button
    #[serde(default, deserialize_with = "given")]
    #[cfg_attr(feature = "apidocs", schema(value_type = Option<String>))]
    pub code: Option<Option<String>>,
    /// Null for no limit
    #[serde(default, deserialize_with = "given")]
    #[cfg_attr(feature = "apidocs", schema(value_type = Option<u32>))]
    pub limit_mins: Option<Option<u32>>,
}

impl GuestChange {
    pub fn apply_to(self, old: &Settings) -> Settings {
        let old = old.clone();
        Settings {
            is_on: self.is_on.unwrap_or(old.is_on),
            name: self.name.unwrap_or(old.name),
            password: self.password.unwrap_or(old.password),
            message: self.message.unwrap_or(old.message),
            code: self.code.unwrap_or(old.code),
            limit_mins: self.limit_mins.unwrap_or(old.limit_mins),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum GuestState {
    #[default]
    Off,
    Starting,
    On,
    Failed,
}

/// What the screen shows
#[derive(Clone, Debug, Default)]
pub struct GuestInfo {
    pub is_on: bool,
    pub state: GuestState,
    pub name: String,
    /// None if anybody can join
    pub password: Option<String>,
    /// What guests must enter on the welcome page, if anything
    pub code: Option<String>,
    /// How many are connected
    pub guests: usize,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Guest {
    pub mac: String,
    pub name: Option<String>,
    /// Whether they got past the welcome page
    pub is_welcomed: bool,
    /// None without a limit
    pub left_secs: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct GuestWifiInfo {
    pub is_on: bool,
    pub state: GuestState,
    pub error: Option<String>,
    pub name: String,
    /// None if anybody can join
    pub password: Option<String>,
    pub message: String,
    /// What guests must enter on the welcome page, if anything
    pub code: Option<String>,
    /// How long each guest may stay, if that's limited
    pub limit_mins: Option<u32>,
    pub guests: Vec<Guest>,
}

/// Who's allowed in until when, and how the second Wi-Fi is doing
pub struct Guests {
    pub settings: Settings,
    /// By MAC address. Those whose time is up stay here, or they could just
    /// start over.
    welcomed: BTreeMap<String, Option<Instant>>,
    /// The channel, while it's on
    pub channel: Option<u8>,
    pub error: Option<String>,
    pub checked_at: Option<Instant>,
    /// Whether leftovers from before were looked at
    pub is_clean: bool,
    /// Ends our DNS server for guests
    pub dns: Option<CancellationToken>,
    pub devices: Vec<Device>,
}

impl Guests {
    pub fn new(settings: Settings) -> Self {
        Guests {
            settings,
            welcomed: BTreeMap::new(),
            channel: None,
            error: None,
            checked_at: None,
            is_clean: false,
            dns: None,
            devices: vec![],
        }
    }

    pub fn welcome(&mut self, mac: &str) {
        let limit = self.settings.limit_mins;
        let end = limit.map(|mins| Instant::now() + Duration::from_secs(mins as u64 * 60));
        self.welcomed.insert(mac.to_string(), end);
    }

    /// Back to the welcome page
    pub fn forget(&mut self, mac: &str) -> bool {
        self.welcomed.remove(mac).is_some()
    }

    pub fn forget_all(&mut self) {
        self.welcomed.clear();
    }

    /// Those who may use the internet now
    pub fn online(&self) -> BTreeSet<String> {
        let now = Instant::now();
        let left = self.welcomed.iter();
        left.filter(|(_, end)| end.is_none_or(|end| now < end))
            .map(|(mac, _)| mac.clone())
            .collect()
    }

    fn state(&self) -> GuestState {
        match self.channel {
            _ if !self.settings.is_on => GuestState::Off,
            Some(_) => GuestState::On,
            None if self.error.is_some() => GuestState::Failed,
            None => GuestState::Starting,
        }
    }

    pub fn info(&self) -> GuestWifiInfo {
        let now = Instant::now();
        let settings = self.settings.clone();
        let devices = self.devices.iter();
        let guests = devices
            .filter(|device| device.is_online || self.welcomed.contains_key(&device.mac))
            .map(|device| {
                let end = self.welcomed.get(&device.mac);
                Guest {
                    mac: device.mac.clone(),
                    name: device.name.clone(),
                    is_welcomed: end.is_some(),
                    left_secs: end
                        .copied()
                        .flatten()
                        .map(|end| end.saturating_duration_since(now).as_secs()),
                }
            })
            .collect();
        GuestWifiInfo {
            is_on: settings.is_on,
            state: self.state(),
            error: self.error.clone().filter(|_| settings.is_on),
            name: settings.name,
            password: settings.password,
            message: settings.message,
            code: settings.code,
            limit_mins: settings.limit_mins,
            guests,
        }
    }

    pub fn screen(&self) -> GuestInfo {
        GuestInfo {
            is_on: self.settings.is_on,
            state: self.state(),
            name: self.settings.name.clone(),
            password: self.settings.password.clone(),
            code: self.settings.code.clone(),
            guests: self.devices.iter().filter(|d| d.is_online).count(),
        }
    }

    /// What a guest sees
    pub fn standing(&self, mac: &str) -> Standing {
        match self.welcomed.get(mac) {
            None => Standing::New { wrong_code: false },
            Some(None) => Standing::Online(None),
            Some(Some(end)) => match end.saturating_duration_since(Instant::now()) {
                Duration::ZERO => Standing::TimeIsUp,
                left => Standing::Online(Some(left)),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Standing {
    New { wrong_code: bool },
    Online(Option<Duration>),
    TimeIsUp,
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' | '<' | '>' | '"' | '\'' | '{' | '}' => out += &format!("&#{};", c as u32),
            c => out.push(c),
        }
    }
    out
}

fn time_text(left: Duration) -> String {
    let count = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match left.as_secs().div_ceil(60) {
        mins if mins < 120 => count(mins, "minute"),
        mins => count((mins + 30) / 60, "hour"),
    }
}

pub fn page(settings: &Settings, standing: Standing) -> String {
    let body = match standing {
        Standing::New { wrong_code } => {
            let problem = if wrong_code {
                r#"<p class="problem" role="alert">That code isn't right. Ask your host for it.</p>"#
            } else {
                ""
            };
            let code = match settings.code {
                Some(_) => format!(
                    r#"<label for="code">Code</label>{problem}<input id="code" name="code" autocomplete="off" autocapitalize="off" autocorrect="off" required>"#
                ),
                None => String::new(),
            };
            format!(
                r#"<p class="message">{}</p><form method="post">{code}<button>Get online</button></form>"#,
                escape(&settings.message)
            )
        }
        Standing::Online(left) => {
            let left = left.map(|left| format!(" for the next {}", time_text(left)));
            let left = left.unwrap_or_default();
            format!(r#"<p class="message">You're online{left}. You can close this page.</p>"#)
        }
        Standing::TimeIsUp => {
            r#"<p class="message">Your time is up. Ask your host if you need more.</p>"#.to_string()
        }
    };
    PAGE.replace("{{NAME}}", &escape(&settings.name))
        .replace("{{BODY}}", &body)
}

/// Whether it's the right one, if there has to be one
fn is_right_code(settings: &Settings, form: &[u8]) -> bool {
    let Some(code) = &settings.code else {
        return true;
    };
    let mut fields = url::form_urlencoded::parse(form);
    fields.any(|(key, value)| key == "code" && value.trim().eq_ignore_ascii_case(code.trim()))
}

struct Portal {
    control: Arc<NetworkControl>,
    /// Held while answering a wrong code
    slow: Mutex<()>,
}

fn fresh(page: impl IntoResponse) -> Response {
    // phones would otherwise still show it once they're online
    ([(header::CACHE_CONTROL, "no-store")], page).into_response()
}

async fn answer_guest(
    State(portal): State<Arc<Portal>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    let control = &portal.control;
    let host = request.headers().get(header::HOST);
    let host = host.and_then(|host| host.to_str().ok()).unwrap_or_default();
    // phones ask some site of their maker, and show what they get instead
    if host.split(':').next() != Some(&GUEST_IP.to_string()) {
        let to = format!("http://{GUEST_IP}/");
        return fresh((StatusCode::FOUND, [(header::LOCATION, to)]));
    }
    let IpAddr::V4(ip) = from.ip() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Some(mac) = control.guest_mac(ip).await else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let is_post = request.method() == axum::http::Method::POST;
    let (settings, mut standing) = control.guest_standing(&mac).await;
    if is_post && let Standing::New { .. } = standing {
        let Ok(form) = axum::body::to_bytes(request.into_body(), MAX_FORM).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        if is_right_code(&settings, &form) {
            standing = control.welcome_guest(&mac).await;
        } else {
            let _one_at_a_time = portal.slow.lock().await;
            tokio::time::sleep(WRONG_CODE_TAKES).await;
            standing = Standing::New { wrong_code: true };
        }
    }
    fresh(Html(page(&settings, standing)))
}

fn router(control: Arc<NetworkControl>) -> Router {
    let portal = Portal {
        control,
        slow: Mutex::default(),
    };
    Router::new()
        .fallback(answer_guest)
        .with_state(Arc::new(portal))
}

/// Shows the welcome page to guests whenever their Wi-Fi is up.
pub async fn run_portal(
    control: Arc<NetworkControl>,
    mut is_up: watch::Receiver<bool>,
    shutdown_token: CancellationToken,
) {
    let app = router(control);
    loop {
        tokio::select! {
            _ = shutdown_token.cancelled() => return,
            result = is_up.wait_for(|is_up| *is_up) => if result.is_err() { return },
        }
        let listener = match TcpListener::bind((GUEST_IP, PORTAL_PORT)).await {
            Ok(listener) => listener,
            Err(e) => {
                warn!("couldn't open the welcome page: {e}");
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        info!("guests can see the welcome page");
        let service = app
            .clone()
            .into_make_service_with_connect_info::<SocketAddr>();
        tokio::select! {
            _ = shutdown_token.cancelled() => return,
            _ = is_up.wait_for(|is_up| !*is_up) => {}
            _ = axum::serve(listener, service) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            is_on: true,
            name: "<b>Sam's</b>".to_string(),
            password: Some("12345678".to_string()),
            message: "Hi & <script>alert(1)</script> {{BODY}}".to_string(),
            code: Some("Blue 12".to_string()),
            limit_mins: Some(120),
        }
    }

    #[test]
    fn test_page() {
        let new = page(&settings(), Standing::New { wrong_code: false });
        assert!(!new.contains("<script") && !new.contains("<b>") && !new.contains("{{"));
        assert!(new.contains("name=\"code\"") && !new.contains("isn't right"));
        assert!(page(&settings(), Standing::New { wrong_code: true }).contains("isn't right"));
        let online = page(
            &settings(),
            Standing::Online(Some(Duration::from_secs(7199))),
        );
        assert!(online.contains("online for the next 2 hours."));
        assert!(!online.contains("<form"));
        assert!(page(&settings(), Standing::TimeIsUp).contains("time is up"));
        assert_eq!(time_text(Duration::from_secs(1)), "1 minute");
        let open = Settings {
            code: None,
            ..settings()
        };
        assert!(!page(&open, Standing::New { wrong_code: false }).contains("name=\"code\""));
    }

    #[test]
    fn test_codes() {
        assert!(is_right_code(&settings(), b"code=+blue+12+"));
        assert!(!is_right_code(&settings(), b"code=blue"));
        assert!(!is_right_code(&settings(), b""));
        let open = Settings {
            code: None,
            ..settings()
        };
        assert!(is_right_code(&open, b""));
        let code = random_code();
        assert!(code.len() == 4 && code.bytes().all(|c| c.is_ascii_digit()));
        assert!(Settings::default().check().is_ok());
    }

    #[test]
    fn test_changes() {
        let change = |json: &str| {
            let change: GuestChange = serde_json::from_str(json).unwrap();
            change.apply_to(&settings())
        };
        assert!(change("{}") == settings());
        let changed = change(r#"{"is_on":false,"password":null,"limit_mins":5}"#);
        assert!(!changed.is_on && changed.password.is_none());
        assert_eq!(
            (changed.limit_mins, changed.code),
            (Some(5), settings().code)
        );
        for bad in [
            r#"{"name":"a\nbridge=bridge0"}"#,
            r#"{"password":"short"}"#,
            r#"{"code":" "}"#,
            r#"{"limit_mins":0}"#,
        ] {
            assert!(change(bad).check().is_err(), "{bad}");
        }
    }

    #[test]
    fn test_time_limit() {
        let mut guests = Guests::new(settings());
        assert_eq!(guests.standing("a"), Standing::New { wrong_code: false });
        guests.welcome("a");
        assert!(matches!(guests.standing("a"), Standing::Online(Some(_))));
        assert!(guests.online().contains("a"));
        guests
            .welcomed
            .insert("a".to_string(), Some(Instant::now()));
        assert_eq!(guests.standing("a"), Standing::TimeIsUp);
        assert!(guests.online().is_empty());
        assert!(guests.forget("a") && !guests.forget("a"));
        guests.settings.limit_mins = None;
        guests.welcome("a");
        assert_eq!(guests.standing("a"), Standing::Online(None));
    }

    #[test]
    fn test_config() {
        let config = settings().config(8);
        assert!(config.contains("channel=8\n") && config.contains("ap_isolate=1\n"));
        assert!(config.contains("wpa_passphrase=12345678\n"));
        let open = Settings {
            password: None,
            ..settings()
        };
        assert!(!open.config(8).contains("wpa"));
    }
}
