//! Web Push (phone/desktop notifications from the installed app).
//!
//! Pure Rust, no OpenSSL: VAPID (RFC 8292) signs a short ES256 JWT, and each payload is
//! encrypted for the browser with "aes128gcm" (RFC 8291 / RFC 8188).
//! The VAPID key pair is generated on first use and stored encrypted in app_settings.

use crate::config::AppConfig;
use crate::db::Database;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use hkdf::Hkdf;
use p256::ecdsa::{signature::Signer, Signature, SigningKey};
use p256::elliptic_curve::sec1::ToSec1Point;
use p256::{PublicKey, SecretKey};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::sync::Mutex;

const VAPID_SETTING: &str = "push_vapid_private";

/// Push services browsers actually use. Subscriptions pointing anywhere else are refused,
/// so a signed-in user can't make the server POST to arbitrary URLs.
const ALLOWED_HOST_SUFFIXES: &[&str] = &[
    "fcm.googleapis.com",
    "android.googleapis.com",
    // Chrome has also issued subscriptions on other Google push hosts (e.g. jmt17.google.com).
    "google.com",
    "push.services.mozilla.com",
    "push.apple.com",
    "notify.windows.com",
];

pub fn endpoint_allowed(endpoint: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(endpoint) else { return false };
    if u.scheme() != "https" || u.port().is_some_and(|p| p != 443) || !u.username().is_empty() {
        return false;
    }
    let Some(host) = u.host_str() else { return false };
    let host = host.to_ascii_lowercase();
    ALLOWED_HOST_SUFFIXES
        .iter()
        .any(|s| host == *s || host.ends_with(&format!(".{s}")))
}

/// Checks a browser subscription's keys: p256dh is an uncompressed P-256 point, auth is 16 bytes.
pub fn keys_valid(p256dh: &str, auth: &str) -> bool {
    let Ok(pk) = B64.decode(p256dh.trim_end_matches('=')) else { return false };
    let Ok(au) = B64.decode(auth.trim_end_matches('=')) else { return false };
    pk.len() == 65 && au.len() == 16 && PublicKey::from_sec1_bytes(&pk).is_ok()
}

/// A fresh P-256 private key from the operating system's random source. Almost any 32 bytes
/// are a valid key; the rare ones that aren't are drawn again.
pub fn new_secret_key() -> SecretKey {
    loop {
        let mut raw = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut raw);
        if let Ok(sk) = SecretKey::from_slice(&raw) {
            return sk;
        }
    }
}

fn load_or_create_key(db: &Database, cfg: &AppConfig) -> Result<SecretKey, String> {
    if let Some(enc) = db.setting_get(VAPID_SETTING) {
        let stored = crate::crypto::decrypt_secret(&enc, cfg)
            .ok()
            .and_then(|b64| B64.decode(b64).ok())
            .and_then(|raw| SecretKey::from_slice(&raw).ok());
        if let Some(sk) = stored {
            return Ok(sk);
        }
        // The server's encryption secret changed, so the old key is unreadable. Start over
        // with a new key; existing subscriptions were made for the old one, so drop them
        // (each phone re-subscribes the next time the app opens).
        tracing::warn!("push: stored VAPID key unreadable (secret changed?); generating a new one");
        let _ = db.delete_all_push_subscriptions();
    }
    let sk = new_secret_key();
    let enc = crate::crypto::encrypt_secret(&B64.encode(sk.to_bytes()), cfg)?;
    db.setting_set(VAPID_SETTING, Some(&enc))?;
    Ok(sk)
}

/// The public "application server key" the browser needs to subscribe (base64url, 65 bytes).
pub fn public_key(db: &Database, cfg: &AppConfig) -> Result<String, String> {
    let sk = load_or_create_key(db, cfg)?;
    Ok(B64.encode(sk.public_key().to_sec1_point(false).as_bytes()))
}

/// RFC 8291 payload encryption. Returns the request body (header + one record).
pub fn encrypt_payload(p256dh: &str, auth: &str, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let ua_pub_bytes = B64.decode(p256dh.trim_end_matches('=')).map_err(|_| "bad p256dh")?;
    let auth_secret = B64.decode(auth.trim_end_matches('=')).map_err(|_| "bad auth")?;
    let ua_pub = PublicKey::from_sec1_bytes(&ua_pub_bytes).map_err(|_| "bad p256dh")?;

    let as_secret = new_secret_key();
    let as_pub = as_secret.public_key().to_sec1_point(false);
    let shared = p256::ecdh::diffie_hellman(as_secret.to_nonzero_scalar(), ua_pub.as_affine());

    let mut salt = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut salt);

    let mut key_info = b"WebPush: info\0".to_vec();
    key_info.extend_from_slice(&ua_pub_bytes);
    key_info.extend_from_slice(as_pub.as_bytes());
    let mut ikm = [0u8; 32];
    Hkdf::<Sha256>::new(Some(&auth_secret), shared.raw_secret_bytes())
        .expand(&key_info, &mut ikm)
        .map_err(|_| "hkdf")?;

    let prk = Hkdf::<Sha256>::new(Some(&salt), &ikm);
    let mut cek = [0u8; 16];
    let mut nonce = [0u8; 12];
    prk.expand(b"Content-Encoding: aes128gcm\0", &mut cek).map_err(|_| "hkdf")?;
    prk.expand(b"Content-Encoding: nonce\0", &mut nonce).map_err(|_| "hkdf")?;

    let mut padded = plaintext.to_vec();
    padded.push(0x02); // last-record delimiter
    let ct = Aes128Gcm::new_from_slice(&cek)
        .map_err(|_| "aes")?
        .encrypt(Nonce::from_slice(&nonce), padded.as_slice())
        .map_err(|_| "aes")?;

    let mut body = Vec::with_capacity(86 + ct.len());
    body.extend_from_slice(&salt);
    body.extend_from_slice(&4096u32.to_be_bytes());
    body.push(as_pub.as_bytes().len() as u8);
    body.extend_from_slice(as_pub.as_bytes());
    body.extend_from_slice(&ct);
    Ok(body)
}

/// RFC 8292 `Authorization: vapid t=..., k=...` header for one push service origin.
pub fn vapid_header(sk: &SecretKey, endpoint: &str, subject: &str) -> Result<String, String> {
    let u = reqwest::Url::parse(endpoint).map_err(|_| "bad endpoint")?;
    let aud = format!("{}://{}", u.scheme(), u.host_str().unwrap_or_default());
    let exp = chrono::Utc::now().timestamp() + 12 * 3600;
    let header = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
    let claims = B64.encode(serde_json::json!({ "aud": aud, "exp": exp, "sub": subject }).to_string());
    let signing_input = format!("{header}.{claims}");
    let sig: Signature = SigningKey::from(sk).sign(signing_input.as_bytes());
    let k = B64.encode(sk.public_key().to_sec1_point(false).as_bytes());
    Ok(format!("vapid t={signing_input}.{}, k={k}", B64.encode(sig.to_bytes())))
}

/// Self-tests capture deliveries here instead of calling real push services.
static TEST_SINK: Mutex<Option<Vec<(String, String)>>> = Mutex::new(None);

pub fn test_sink_enable() {
    *TEST_SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::new());
}

/// (user_id, payload JSON) pairs delivered since the last call.
pub fn test_sink_take() -> Vec<(String, String)> {
    TEST_SINK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .map(std::mem::take)
        .unwrap_or_default()
}

/// What a notification shows and where tapping it goes.
pub struct Notice {
    pub title: String,
    pub body: String,
    pub url: String,
    /// Notifications with the same tag replace each other instead of piling up.
    pub tag: String,
}

/// Sends to every device each user turned notifications on for. Never fails the caller:
/// errors are logged, and subscriptions the push service says are gone are deleted.
pub async fn notify_users(db: &Database, cfg: &AppConfig, user_ids: &[String], n: &Notice) {
    let payload = serde_json::json!({
        "title": n.title, "body": n.body, "url": n.url, "tag": n.tag,
    })
    .to_string();

    if let Some(sink) = TEST_SINK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        for uid in user_ids {
            if !db.list_push_subscriptions(uid).unwrap_or_default().is_empty() {
                sink.push((uid.clone(), payload.clone()));
                db.count_today("push_sent");
            }
        }
        return;
    }

    let sk = match load_or_create_key(db, cfg) {
        Ok(k) => k,
        Err(e) => {
            tracing::warn!("push: no VAPID key: {e}");
            return;
        }
    };
    let subject = push_subject(cfg);
    let client = match push_client() {
        Ok(c) => c,
        Err(_) => return,
    };
    for uid in user_ids {
        for sub in db.list_push_subscriptions(uid).unwrap_or_default() {
            if !endpoint_allowed(&sub.endpoint) {
                let _ = db.delete_push_subscription(&sub.endpoint);
                continue;
            }
            let (Ok(body), Ok(auth)) = (
                encrypt_payload(&sub.p256dh, &sub.auth, payload.as_bytes()),
                vapid_header(&sk, &sub.endpoint, &subject),
            ) else {
                continue;
            };
            let res = deliver(&client, &sub.endpoint, &auth, &body, &topic_for(&n.tag)).await;
            match res {
                Ok(r) if r.status().is_success() => db.count_today("push_sent"),
                Ok(r) if r.status().as_u16() == 404 || r.status().as_u16() == 410 => {
                    // That phone turned notifications off or removed the app: normal, not a failure.
                    db.count_today("push_gone");
                    let _ = db.delete_push_subscription(&sub.endpoint);
                }
                Ok(r) => {
                    let code = r.status().as_u16();
                    let why = format!("Notification refused by {} ({code}{})", service_name(&sub.endpoint), refusal_reason(r).await);
                    tracing::warn!("push: {why}");
                    db.count_today("push_failed");
                    db.ops_add("push", "", &why);
                }
                Err(e) => {
                    // The error text can include the subscription's private URL, so drop that.
                    tracing::warn!("push: send failed: {}", e.without_url());
                    db.count_today("push_failed");
                    let why = format!("Couldn't reach {} to send a notification", service_name(&sub.endpoint));
                    db.ops_add("push", "", &why);
                }
            }
        }
    }
}

/// Never follows redirects: `endpoint_allowed` only vouches for the address it checked.
fn push_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// Posts one encrypted message. Services differ in how strictly they check the optional
/// headers, and those are never worth losing a notification over: a 400 gets one plain retry.
async fn deliver(
    client: &reqwest::Client,
    endpoint: &str,
    auth: &str,
    body: &[u8],
    topic: &str,
) -> Result<reqwest::Response, reqwest::Error> {
    let plain = || {
        client
            .post(endpoint)
            .header("Authorization", auth)
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header("TTL", "86400")
            .body(body.to_vec())
    };
    let first = plain().header("Urgency", "normal").header("Topic", topic).send().await?;
    if first.status().as_u16() != 400 {
        return Ok(first);
    }
    tracing::warn!("push: {} answered 400{}; retrying plain", service_name(endpoint), refusal_reason(first).await);
    plain().send().await
}

/// The short code some services give for a refusal (Apple: `{"reason":"BadWebPushTopic"}`),
/// as ": BadWebPushTopic", or nothing. Only a plain word is kept, since it ends up in the log.
async fn refusal_reason(mut r: reqwest::Response) -> String {
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = r.chunk().await {
        body.extend_from_slice(&chunk);
        if body.len() > 4096 {
            return String::new();
        }
    }
    reason_word(&body).map(|w| format!(": {w}")).unwrap_or_default()
}

fn reason_word(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let word = v.get("reason")?.as_str()?;
    let plain = !word.is_empty() && word.len() <= 40 && word.chars().all(|c| c.is_ascii_alphanumeric());
    plain.then(|| word.to_string())
}

/// Who runs the push service, in words.
fn service_name(endpoint: &str) -> &'static str {
    let host = reqwest::Url::parse(endpoint)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_default();
    match host.as_str() {
        h if h.ends_with("apple.com") => "Apple",
        h if h.ends_with("mozilla.com") => "Mozilla",
        h if h.ends_with("windows.com") => "Microsoft",
        h if h.ends_with("google.com") || h.ends_with("googleapis.com") => "Google",
        _ => "the push service",
    }
}

/// Push services want a contact for the sender: the site's own https address works.
fn push_subject(cfg: &AppConfig) -> String {
    let base = cfg.public_base_url();
    if base.starts_with("https://") && !base.contains("localhost") {
        base.trim_end_matches('/').to_string()
    } else {
        "mailto:admin@framehub.invalid".to_string()
    }
}

/// The Topic header lets the push service drop an older undelivered message for the same
/// thing. It must be at most 32 URL-safe base64 characters; a hash is always exactly that,
/// and unlike a shortened tag it never mixes up two different things.
fn topic_for(tag: &str) -> String {
    B64.encode(&Sha256::digest(tag.as_bytes())[..24])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decrypt as a browser would (RFC 8291 receiver side) to prove the sender is correct.
    fn browser_decrypt(ua_secret: &SecretKey, auth: &[u8], body: &[u8]) -> Vec<u8> {
        let salt = &body[0..16];
        let rs = u32::from_be_bytes(body[16..20].try_into().unwrap());
        assert_eq!(rs, 4096);
        let idlen = body[20] as usize;
        let as_pub_bytes = &body[21..21 + idlen];
        let ct = &body[21 + idlen..];
        let as_pub = PublicKey::from_sec1_bytes(as_pub_bytes).unwrap();
        let shared = p256::ecdh::diffie_hellman(ua_secret.to_nonzero_scalar(), as_pub.as_affine());
        let ua_pub = ua_secret.public_key().to_sec1_point(false);
        let mut info = b"WebPush: info\0".to_vec();
        info.extend_from_slice(ua_pub.as_bytes());
        info.extend_from_slice(as_pub_bytes);
        let mut ikm = [0u8; 32];
        Hkdf::<Sha256>::new(Some(auth), shared.raw_secret_bytes()).expand(&info, &mut ikm).unwrap();
        let prk = Hkdf::<Sha256>::new(Some(salt), &ikm);
        let mut cek = [0u8; 16];
        let mut nonce = [0u8; 12];
        prk.expand(b"Content-Encoding: aes128gcm\0", &mut cek).unwrap();
        prk.expand(b"Content-Encoding: nonce\0", &mut nonce).unwrap();
        let mut pt = Aes128Gcm::new_from_slice(&cek).unwrap().decrypt(Nonce::from_slice(&nonce), ct).unwrap();
        assert_eq!(pt.pop(), Some(0x02));
        pt
    }

    #[test]
    fn payload_round_trips_through_browser_decryption() {
        let ua = new_secret_key();
        let mut auth = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut auth);
        let p256dh = B64.encode(ua.public_key().to_sec1_point(false).as_bytes());
        let auth_b64 = B64.encode(auth);
        assert!(keys_valid(&p256dh, &auth_b64));
        let msg = br#"{"title":"Hi","body":"A photo is waiting"}"#;
        let body = encrypt_payload(&p256dh, &auth_b64, msg).unwrap();
        assert_eq!(browser_decrypt(&ua, &auth, &body), msg);
    }

    #[test]
    fn vapid_jwt_verifies_with_public_key() {
        use p256::ecdsa::{signature::Verifier, VerifyingKey};
        let sk = new_secret_key();
        let h = vapid_header(&sk, "https://fcm.googleapis.com/fcm/send/abc", "https://example.com").unwrap();
        let t = h.strip_prefix("vapid t=").unwrap().split(", k=").next().unwrap();
        let (input, sig) = t.rsplit_once('.').unwrap();
        let claims: serde_json::Value =
            serde_json::from_slice(&B64.decode(input.split('.').nth(1).unwrap()).unwrap()).unwrap();
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
        let sig = Signature::from_slice(&B64.decode(sig).unwrap()).unwrap();
        VerifyingKey::from(sk.public_key()).verify(input.as_bytes(), &sig).unwrap();
    }

    #[test]
    fn topics_are_valid_base64_and_distinct() {
        let long = "battery-odd-0b8f7c1e-1111-4222-8333-94445555666";
        for tag in ["framehub-test", "", "note-1", long] {
            let t = topic_for(tag);
            assert_eq!(t.len(), 32);
            assert_eq!(B64.decode(&t).unwrap().len(), 24);
        }
        assert_eq!(topic_for("note-1"), topic_for("note-1"));
        assert_ne!(topic_for(&format!("{long}7")), topic_for(&format!("{long}8")));
    }

    #[test]
    fn refusal_reasons_keep_only_a_plain_word() {
        assert_eq!(reason_word(br#"{"reason":"BadWebPushTopic"}"#).as_deref(), Some("BadWebPushTopic"));
        assert_eq!(reason_word(br#"{"reason":"see https://x/secret"}"#), None);
        assert_eq!(reason_word(b"<html>nope</html>"), None);
    }

    /// A service that rejects the optional headers still gets the message, on one retry;
    /// one that rejects everything is asked exactly twice.
    #[tokio::test]
    async fn a_400_is_retried_once_without_optional_headers() {
        use axum::{http::{HeaderMap, StatusCode}, routing::post, Router};
        use std::sync::atomic::{AtomicUsize, Ordering};
        static HITS: AtomicUsize = AtomicUsize::new(0);
        let app = Router::new()
            .route("/strict", post(|h: HeaderMap, b: axum::body::Bytes| async move {
                HITS.fetch_add(1, Ordering::SeqCst);
                let extra = h.contains_key("topic") || h.contains_key("urgency");
                if extra || h.get("ttl").is_none() || &b[..] != b"hello" {
                    (StatusCode::BAD_REQUEST, r#"{"reason":"BadWebPushTopic"}"#)
                } else {
                    (StatusCode::CREATED, "")
                }
            }))
            .route("/never", post(|| async {
                HITS.fetch_add(1, Ordering::SeqCst);
                (StatusCode::BAD_REQUEST, r#"{"reason":"BadWebPushToken"}"#)
            }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let c = reqwest::Client::new();

        let r = deliver(&c, &format!("{base}/strict"), "a", b"hello", &topic_for("x")).await.unwrap();
        assert_eq!(r.status().as_u16(), 201);
        assert_eq!(HITS.swap(0, Ordering::SeqCst), 2);

        let r = deliver(&c, &format!("{base}/never"), "a", b"hello", &topic_for("x")).await.unwrap();
        assert_eq!(r.status().as_u16(), 400);
        assert_eq!(refusal_reason(r).await, ": BadWebPushToken");
        assert_eq!(HITS.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn only_real_push_services_are_allowed() {
        assert!(endpoint_allowed("https://fcm.googleapis.com/fcm/send/x"));
        assert!(endpoint_allowed("https://web.push.apple.com/QOk"));
        assert!(endpoint_allowed("https://updates.push.services.mozilla.com/wpush/v2/x"));
        assert!(endpoint_allowed("https://wns2-by3p.notify.windows.com/w/?token=x"));
        assert!(!endpoint_allowed("http://fcm.googleapis.com/x"));
        assert!(!endpoint_allowed("https://evilfcm.googleapis.com.attacker.net/x"));
        assert!(!endpoint_allowed("https://notfcm.googleapis.com.evil/x"));
        assert!(!endpoint_allowed("https://192.168.1.1/x"));
        assert!(!endpoint_allowed("https://fcm.googleapis.com:8443/x"));
        assert!(!endpoint_allowed("https://user@fcm.googleapis.com/x"));
        assert!(!endpoint_allowed("https://localhost/x"));
    }

    /// Only known push services are allowed, so a redirect must not lead anywhere else.
    #[tokio::test]
    async fn redirects_are_not_followed() {
        use axum::{response::Redirect, routing::{any, post}, Router};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let reached = Arc::new(AtomicBool::new(false));
        let flag = reached.clone();
        let app = Router::new()
            .route("/push", post(|| async { Redirect::temporary("/elsewhere") }))
            .route("/elsewhere", any(move || {
                flag.store(true, Ordering::SeqCst);
                async { "ok" }
            }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let r = deliver(&push_client().unwrap(), &format!("{base}/push"), "vapid x", b"x", "t").await.unwrap();
        assert_eq!(r.status().as_u16(), 307);
        assert!(!reached.load(Ordering::SeqCst), "the redirect was followed");
    }

    /// Every phone's sign-up is tied to the server's key pair, so a library update must read
    /// the stored bytes back as the same pair. Key pair from RFC 8291, section 5.
    #[test]
    fn a_stored_key_keeps_its_public_key() {
        let stored = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw";
        let sk = SecretKey::from_slice(&B64.decode(stored).unwrap()).unwrap();
        assert_eq!(
            B64.encode(sk.public_key().to_sec1_point(false).as_bytes()),
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
        );
        assert_eq!(B64.encode(sk.to_bytes()), stored);
    }
}
