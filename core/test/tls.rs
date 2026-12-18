use super::*;
use axum::{Router, routing::get};
use openssl::ssl::{SslConnector, SslSession, SslSessionCacheMode, SslStream as BlockingSslStream};
use std::{
    io::{Read, Write},
    sync::{Arc, Mutex},
};

/// A self-signed certificate for localhost and its key, good for a day, as PEM files in a fresh
/// directory.
fn localhost_certificate() -> (std::path::PathBuf, std::path::PathBuf) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let now = now.as_secs() as i64;
    localhost_certificate_good(now, now + 86_400)
}

/// The same, good from `not_before` to `not_after` (unix seconds).
fn localhost_certificate_good(
    not_before: i64,
    not_after: i64,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_nid(Nid::COMMONNAME, "localhost")
        .unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::from_unix(not_before).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::from_unix(not_after).unwrap())
        .unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    let dir = std::env::temp_dir().join(format!("bettertest-tls-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let (cert_path, key_path) = (dir.join("boss.crt"), dir.join("boss.key"));
    std::fs::write(&cert_path, cert.build().to_pem().unwrap()).unwrap();
    std::fs::write(&key_path, key.private_key_to_pem_pkcs8().unwrap()).unwrap();
    (cert_path, key_path)
}

struct Visit {
    alpn: Option<Vec<u8>>,
    resumed: bool,
    reply: String,
}

/// One connection, as a browser makes it: offering HTTP/2 first, and the session of an earlier
/// visit if there was one.
fn visit(connector: &SslConnector, addr: SocketAddr, session: Option<SslSession>) -> Visit {
    let mut ssl = connector
        .configure()
        .unwrap()
        .verify_hostname(false)
        .into_ssl("localhost")
        .unwrap();
    if let Some(session) = session {
        // SAFETY: the session came from a connection of this same connector.
        unsafe { ssl.set_session(&session).unwrap() };
    }
    let tcp = std::net::TcpStream::connect(addr).unwrap();
    let mut tls = BlockingSslStream::new(ssl, tcp).unwrap();
    tls.connect().unwrap();
    tls.write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n")
        .unwrap();
    let mut reply = Vec::new();
    while !reply.ends_with(b"hello") {
        let mut chunk = [0; 1024];
        let n = tls.read(&mut chunk).unwrap();
        assert!(
            n > 0,
            "connection closed after {:?}",
            String::from_utf8_lossy(&reply)
        );
        reply.extend_from_slice(&chunk[..n]);
    }
    // Closed cleanly: OpenSSL resumes no session whose connection ended without a close_notify.
    let _ = tls.shutdown();
    Visit {
        alpn: tls.ssl().selected_alpn_protocol().map(<[u8]>::to_vec),
        resumed: tls.ssl().session_reused(),
        reply: String::from_utf8_lossy(&reply).into_owned(),
    }
}

/// iPhone Safari loaded the page over HTTP/2 from the boss but never started the app (#15), and
/// does over HTTP/1.1 with the same optional client certificate request. So the boss offers no
/// HTTP/2, and a second visit still resumes its TLS session.
#[tokio::test]
async fn boss_speaks_http1_over_tls_and_resumes_sessions() {
    let (cert, key) = localhost_certificate();
    let tls = load(&cert, &key).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route("/", get(|| async { "hello" }));
    spawn(async move { axum::serve(listen(listener, &tls).unwrap(), app).await });

    let visits = tokio::task::spawn_blocking(move || {
        // The sessions the boss hands out (TLS 1.3 tickets), as a browser keeps them.
        let sessions = Arc::new(Mutex::new(Vec::new()));
        let mut connector = SslConnector::builder(SslMethod::tls_client()).unwrap();
        connector.set_verify(SslVerifyMode::NONE);
        connector.set_alpn_protos(b"\x02h2\x08http/1.1").unwrap();
        connector.set_session_cache_mode(SslSessionCacheMode::CLIENT);
        let kept = sessions.clone();
        connector.set_new_session_callback(move |_, session| crate::lock(&kept).push(session));
        let connector = connector.build();
        let first = visit(&connector, addr, None);
        let session = crate::lock(&sessions).pop();
        assert!(
            session.is_some(),
            "the boss handed out no session to resume"
        );
        let second = visit(&connector, addr, session);
        [first, second]
    })
    .await
    .unwrap();

    for (n, visit) in visits.iter().enumerate() {
        assert_eq!(visit.alpn, None, "visit {n} negotiated a protocol");
        assert!(
            visit.reply.starts_with("HTTP/1.1 200") && visit.reply.ends_with("hello"),
            "visit {n} got {:?}",
            visit.reply
        );
    }
    assert!(!visits[0].resumed);
    assert!(visits[1].resumed, "the second visit did a full handshake");
}

/// A certificate that has expired keeps the boss from starting, saying when it expired. One in date
/// says which names it covers.
#[test]
fn an_expired_certificate_is_refused_saying_when() {
    let (cert, key) = localhost_certificate();
    let https = load(&cert, &key).unwrap().https().unwrap();
    assert_eq!(https.names, ["localhost"]);
    std::fs::remove_dir_all(cert.parent().unwrap()).unwrap();

    let (cert, key) = localhost_certificate_good(1_600_000_000, 1_700_000_000);
    let refused = load(&cert, &key).err();
    let said = format!("{} expired on Nov 14 22:13:20 2023 GMT", cert.display());
    assert_eq!(refused, Some(said));
    std::fs::remove_dir_all(cert.parent().unwrap()).unwrap();
}

/// Expiry is a moment, not a day: a certificate that ran out a few hours ago, today, is refused too.
#[test]
fn a_certificate_that_expired_hours_ago_is_refused() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let now = now.as_secs() as i64;
    let (cert, key) = localhost_certificate_good(now - 86_400, now - 3 * 3600);
    let expired = Asn1Time::from_unix(now - 3 * 3600).unwrap();
    let said = format!("{} expired on {}", cert.display(), *expired);
    assert_eq!(load(&cert, &key).err(), Some(said));
    std::fs::remove_dir_all(cert.parent().unwrap()).unwrap();
}

/// Every socket the boss accepts is no delay, over HTTPS as over plain HTTP: otherwise a reply
/// written in pieces waits ~40 ms for the client's delayed ack.
#[tokio::test]
async fn sockets_are_no_delay_over_https_and_plain_http() {
    let (cert, key) = localhost_certificate();
    let tls = load(&cert, &key).unwrap();
    let mut https = listen(TcpListener::bind("127.0.0.1:0").await.unwrap(), &tls).unwrap();
    let addr = https.local_addr().unwrap();
    // Kept open, in its handle, until the boss has its end.
    let _client = tokio::task::spawn_blocking(move || {
        let mut connector = SslConnector::builder(SslMethod::tls_client()).unwrap();
        connector.set_verify(SslVerifyMode::NONE);
        let tcp = std::net::TcpStream::connect(addr).unwrap();
        connector.build().connect("localhost", tcp).unwrap()
    });
    let (stream, _) = https.accept().await;
    assert!(stream.get_ref().nodelay().unwrap());

    let mut plain = PlainListener(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let addr = plain.local_addr().unwrap();
    let _client = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (stream, _) = plain.accept().await;
    assert!(stream.nodelay().unwrap());
}
