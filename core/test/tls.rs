use super::*;
use axum::{Router, routing::get};
use openssl::ssl::{SslConnector, SslSession, SslSessionCacheMode, SslStream as BlockingSslStream};
use openssl::{pkey::Private, x509::extension::SubjectAlternativeName};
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

/// Once nobody serves an HTTPS listener (its server stopped), its port is free: the task accepting
/// connections for it kept the socket, and took and shook hands with every client forever.
#[tokio::test]
async fn a_listener_nobody_serves_lets_its_port_go() {
    let (cert, key) = localhost_certificate();
    let tls = load(&cert, &key).unwrap();
    let https = listen(TcpListener::bind("127.0.0.1:0").await.unwrap(), &tls).unwrap();
    let addr = https.local_addr().unwrap();
    assert!(TcpStream::connect(addr).await.is_ok());
    drop(https);
    let started = std::time::Instant::now();
    while TcpStream::connect(addr).await.is_ok() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{addr} still takes connections"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        TcpListener::bind(addr).await.is_ok(),
        "{addr} is still taken"
    );
}

/// A certificate authority of its own, made fresh, as an infosec team's is: never in any trust
/// store until someone puts it there.
fn certificate_authority(name: &str) -> (X509, PKey<Private>) {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap();
    let mut subject = X509NameBuilder::new().unwrap();
    subject.append_entry_by_nid(Nid::COMMONNAME, name).unwrap();
    let subject = subject.build();
    let mut cert = certificate_good_for_a_day();
    cert.set_subject_name(&subject).unwrap();
    cert.set_issuer_name(&subject).unwrap();
    cert.set_pubkey(&key).unwrap();
    let ca = BasicConstraints::new().critical().ca().build().unwrap();
    cert.append_extension(ca).unwrap();
    let usage = KeyUsage::new().critical().key_cert_sign().build().unwrap();
    cert.append_extension(usage).unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    (cert.build(), key)
}

/// A certificate for 127.0.0.1 and localhost that `ca` signed, and its key.
fn signed_by(ca: &X509, ca_key: &PKey<Private>) -> (X509, PKey<Private>) {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap();
    let mut subject = X509NameBuilder::new().unwrap();
    subject
        .append_entry_by_nid(Nid::COMMONNAME, "localhost")
        .unwrap();
    let mut cert = certificate_good_for_a_day();
    cert.set_subject_name(&subject.build()).unwrap();
    cert.set_issuer_name(ca.subject_name()).unwrap();
    cert.set_pubkey(&key).unwrap();
    let names = SubjectAlternativeName::new()
        .dns("localhost")
        .ip("127.0.0.1")
        .build(&cert.x509v3_context(Some(ca), None))
        .unwrap();
    cert.append_extension(names).unwrap();
    let server = ExtendedKeyUsage::new().server_auth().build().unwrap();
    cert.append_extension(server).unwrap();
    cert.sign(ca_key, MessageDigest::sha256()).unwrap();
    (cert.build(), key)
}

fn certificate_good_for_a_day() -> openssl::x509::X509Builder {
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    let mut serial = BigNum::new().unwrap();
    serial.rand(128, MsbOption::MAYBE_ZERO, false).unwrap();
    cert.set_serial_number(&serial.to_asn1_integer().unwrap())
        .unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    cert
}

/// The url a run of `fetch_trusting_the_environment` fetches, given in its environment.
const FETCH_URL: &str = "BETTERTEST_TEST_FETCH_URL";

/// Not a test of its own: `https_trusts_the_ca_store_found_at_runtime` runs it, in a process whose
/// environment says where the trust store is. Fetches FETCH_URL with the client the boss and
/// dispatch use, and says what came of it.
#[tokio::test]
#[ignore]
async fn fetch_trusting_the_environment() {
    let url =
        std::env::var(FETCH_URL).expect("https_trusts_the_ca_store_found_at_runtime runs this");
    match crate::client::http().unwrap().get(&url).send().await {
        Ok(response) => println!("fetched: {}", response.text().await.unwrap()),
        Err(e) => println!("refused: {}", crate::client::why(&e)),
    }
}

/// bettertest may run where infosec intercepts TLS with their own CA, installed in the machine's
/// trust store. So HTTPS verifies against the store it finds when it runs, never roots of its own:
/// a server whose CA is in the store (as a bundle file, or a directory of hashed names, the two ways
/// distros keep one) is trusted, and the same server is refused once the store lacks its CA. Each
/// fetch is a process of its own, since a process reads where its store is once.
#[tokio::test]
async fn https_trusts_the_ca_store_found_at_runtime() {
    let dir = std::env::temp_dir().join(format!("bettertest-ca-store-{}", uuid::Uuid::new_v4()));
    let hashed = dir.join("certs");
    std::fs::create_dir_all(&hashed).unwrap();
    let (ca, ca_key) = certificate_authority("bettertest test infosec CA");
    let (other, _) = certificate_authority("bettertest test other CA");
    let (cert, key) = signed_by(&ca, &ca_key);
    let (bundle, other_bundle) = (dir.join("ca.pem"), dir.join("other.pem"));
    std::fs::write(&bundle, ca.to_pem().unwrap()).unwrap();
    std::fs::write(&other_bundle, other.to_pem().unwrap()).unwrap();
    let hash = format!("{:08x}.0", ca.subject_name_hash());
    std::fs::write(hashed.join(hash), ca.to_pem().unwrap()).unwrap();
    let (cert_path, key_path) = (dir.join("server.crt"), dir.join("server.key"));
    std::fs::write(&cert_path, cert.to_pem().unwrap()).unwrap();
    std::fs::write(&key_path, key.private_key_to_pem_pkcs8().unwrap()).unwrap();

    // The server is the boss's own HTTPS, on the certificate the CA signed.
    let tls = load(&cert_path, &key_path).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    let app = Router::new().route("/", get(|| async { "trusted" }));
    spawn(async move { axum::serve(listen(listener, &tls).unwrap(), app).await });

    let fetch = |store: Option<(&'static str, std::path::PathBuf)>| {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["tls::tests::fetch_trusting_the_environment", "--exact"]);
        child
            .args(["--ignored", "--nocapture"])
            .env(FETCH_URL, &url);
        // Whatever store this process was told of is not the child's.
        child.env_remove("SSL_CERT_FILE").env_remove("SSL_CERT_DIR");
        child.envs(store);
        tokio::task::spawn_blocking(move || {
            let out = child.output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success() && said.contains("1 passed"), "{said}");
            said.into_owned()
        })
    };
    let trusted = [("SSL_CERT_FILE", bundle), ("SSL_CERT_DIR", hashed)];
    let refused = [Some(("SSL_CERT_FILE", other_bundle)), None];
    let trusted = trusted.map(|store| fetch(Some(store)));
    let refused = refused.map(fetch);
    for said in trusted {
        let said = said.await.unwrap();
        assert!(said.contains("fetched: trusted"), "{said}");
    }
    for said in refused {
        let said = said.await.unwrap();
        assert!(
            said.contains("refused: ") && said.contains("certificate verify failed"),
            "{said}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// HTTPS is OpenSSL's, vendored and statically linked, through native-tls, which finds the machine's
/// store when it runs. Nothing the binary is built from brings rustls instead, or a set of roots
/// baked in (webpki-roots), which would trust what the binary was built with rather than the
/// machine. Cargo.lock would say otherwise: it lists reqwest's optional rustls, which is never
/// built. The tree is the host's, whose crates the build has downloaded, so it needs no network.
#[test]
fn https_is_openssl_with_no_roots_of_its_own() {
    let tree = std::process::Command::new(env!("CARGO"))
        .args([
            "tree",
            "--offline",
            "-p",
            "bettertest",
            "-e",
            "normal,build",
        ])
        .args(["--prefix", "none", "--format", "{p}"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&tree.stderr);
    assert!(tree.status.success(), "{errors}");
    let said = String::from_utf8_lossy(&tree.stdout);
    let crates: std::collections::BTreeSet<&str> = said
        .lines()
        .filter_map(|line| line.split(' ').next())
        .collect();
    let baked_in = [
        "rustls",
        "rustls-native-certs",
        "webpki-roots",
        "webpki-root-certs",
    ];
    for name in baked_in {
        assert!(!crates.contains(name), "the binary is built with {name}");
    }
    for name in ["native-tls", "openssl-src"] {
        assert!(crates.contains(name), "the binary is built without {name}");
    }
}

/// A self-signed certificate good for a day, with `common` as its CN (if any) and `dns` and `ips`
/// as its alternative names, and its key, as PEM files in a fresh directory.
fn certificate_naming(
    common: Option<&str>,
    dns: &[&str],
    ips: &[&str],
) -> (std::path::PathBuf, std::path::PathBuf) {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap();
    let mut subject = X509NameBuilder::new().unwrap();
    subject
        .append_entry_by_nid(Nid::ORGANIZATIONNAME, "site")
        .unwrap();
    if let Some(common) = common {
        subject
            .append_entry_by_nid(Nid::COMMONNAME, common)
            .unwrap();
    }
    let subject = subject.build();
    let mut cert = certificate_good_for_a_day();
    cert.set_subject_name(&subject).unwrap();
    cert.set_issuer_name(&subject).unwrap();
    cert.set_pubkey(&key).unwrap();
    if !dns.is_empty() || !ips.is_empty() {
        let mut names = SubjectAlternativeName::new();
        for name in dns {
            names.dns(name);
        }
        for ip in ips {
            names.ip(ip);
        }
        let names = names.build(&cert.x509v3_context(None, None)).unwrap();
        cert.append_extension(names).unwrap();
    }
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    write_pair(&cert.build(), &key)
}

fn write_pair(cert: &X509, key: &PKey<Private>) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("bettertest-tls-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let (cert_path, key_path) = (dir.join("boss.crt"), dir.join("boss.key"));
    std::fs::write(&cert_path, cert.to_pem().unwrap()).unwrap();
    std::fs::write(&key_path, key.private_key_to_pem_pkcs8().unwrap()).unwrap();
    (cert_path, key_path)
}

/// Workers check the certificate against one name it covers: its first DNS name, a wildcard's
/// standing for a host under it. The settings page lists every DNS name, and the CN counts only
/// for a certificate that has none.
#[test]
fn a_certificate_s_names_come_from_its_dns_names_then_its_cn() {
    let names = |common, dns: &[&str], ips: &[&str]| {
        let (cert, key) = certificate_naming(common, dns, ips);
        let tls = load(&cert, &key).unwrap();
        std::fs::remove_dir_all(cert.parent().unwrap()).unwrap();
        (tls.name.clone(), tls.https().unwrap().names)
    };
    let both = ["ci.site.example", "*.site.example"];
    assert_eq!(
        names(Some("ignored"), &both, &["10.0.0.5"]),
        (
            "ci.site.example".into(),
            vec![both[0].into(), both[1].into()]
        )
    );
    assert_eq!(
        names(None, &["*.site.example", "ci.site.example"], &[]),
        (
            "boss.site.example".into(),
            vec!["*.site.example".into(), "ci.site.example".into()]
        )
    );
    assert_eq!(
        names(Some("ci.site.example"), &[], &[]),
        ("ci.site.example".into(), vec!["ci.site.example".into()])
    );
    // Only an IP: the CN is still the name workers check, as OpenSSL does.
    assert_eq!(
        names(Some("boss"), &[], &["10.0.0.5"]),
        ("boss".into(), vec!["boss".into()])
    );
}

/// A certificate that names no host leaves workers nothing to check it against, so the boss does
/// not start with it.
#[test]
fn a_certificate_naming_no_host_is_refused() {
    let (cert, key) = certificate_naming(None, &[], &["10.0.0.5"]);
    let said = format!("{} names no host", cert.display());
    assert_eq!(load(&cert, &key).err(), Some(said));
    std::fs::remove_dir_all(cert.parent().unwrap()).unwrap();
}

/// A key that is not the certificate's, a file that is no PEM certificate, and files that are not
/// there each stop the boss, saying which file.
#[test]
fn a_certificate_and_key_that_do_not_go_together_are_refused_saying_which() {
    let (cert, key) = localhost_certificate();
    let (other_cert, other_key) = localhost_certificate();
    let refused = load(&cert, &other_key).err().unwrap();
    let start = format!(
        "could not use {} as the PEM key of {}: ",
        other_key.display(),
        cert.display()
    );
    assert!(refused.starts_with(&start), "{refused}");

    // A key where the certificate should be, and the other way round.
    let refused = load(&key, &key).err().unwrap();
    let start = format!("could not use {} as a PEM certificate: ", key.display());
    assert!(refused.starts_with(&start), "{refused}");
    let refused = load(&cert, &cert).err().unwrap();
    let start = format!("could not use {} as the PEM key of ", cert.display());
    assert!(refused.starts_with(&start), "{refused}");

    let garbage = cert.with_file_name("garbage.crt");
    std::fs::write(&garbage, "not a certificate at all").unwrap();
    let refused = load(&garbage, &key).err().unwrap();
    let start = format!("could not use {} as a PEM certificate: ", garbage.display());
    assert!(refused.starts_with(&start), "{refused}");

    let missing = cert.with_file_name("missing.crt");
    let refused = load(&missing, &key).err().unwrap();
    let start = format!("could not use {} as a PEM certificate: ", missing.display());
    assert!(refused.starts_with(&start), "{refused}");
    let missing = cert.with_file_name("missing.key");
    let refused = load(&cert, &missing).err().unwrap();
    let start = format!("could not use {} as the PEM key of ", missing.display());
    assert!(refused.starts_with(&start), "{refused}");

    for dir in [cert.parent().unwrap(), other_cert.parent().unwrap()] {
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// A certificate in date says how long it has left, for the settings page's warning.
#[test]
fn a_certificate_says_how_long_it_has_left() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let now = now.as_secs() as i64;
    let (cert, key) = localhost_certificate_good(now - 86_400, now + 20 * 86_400 + 3600);
    let https = load(&cert, &key).unwrap().https().unwrap();
    assert_eq!(https.days_left, 20);
    let expires = Asn1Time::from_unix(now + 20 * 86_400 + 3600).unwrap();
    assert_eq!(https.expires, expires.to_string());
    std::fs::remove_dir_all(cert.parent().unwrap()).unwrap();
}

/// What New Certificate hands over: a PKCS#12 file its password opens, holding a key and the
/// certificate for it, a client certificate for two years, named for its user, whose fingerprint
/// is the one the boss keeps. A user's name longer than X.509 holds is cut to 64 characters rather
/// than failing (it was a 500), each character whole.
#[test]
fn a_client_certificate_is_its_user_s_whatever_the_name() {
    let long = "a".repeat(200);
    let wide = "ü".repeat(70);
    let mut fingerprints = std::collections::HashSet::new();
    for (user, common) in [
        ("intern", "intern".to_string()),
        (long.as_str(), "a".repeat(64)),
        (wide.as_str(), "ü".repeat(64)),
        ("x", "x".into()),
    ] {
        let made = client_certificate(user, "laptop 1").unwrap();
        assert_eq!(made.password.len(), 12);
        assert!(
            made.password.chars().all(|c| c.is_ascii_alphanumeric()),
            "{}",
            made.password
        );
        let opened = Pkcs12::from_der(&made.p12)
            .unwrap()
            .parse2(&made.password)
            .unwrap();
        assert!(
            Pkcs12::from_der(&made.p12)
                .unwrap()
                .parse2("wrong")
                .is_err()
        );
        let (cert, key) = (opened.cert.unwrap(), opened.pkey.unwrap());
        assert!(cert.public_key().unwrap().public_eq(&key));
        assert!(cert.verify(&key).unwrap());
        let name = cert.subject_name();
        let entry = |nid| {
            let mut entries = name.entries_by_nid(nid);
            entries.next().unwrap().data().to_string().unwrap()
        };
        assert_eq!(entry(Nid::COMMONNAME), common);
        assert_eq!(entry(Nid::ORGANIZATIONNAME), "bettertest");
        assert_eq!(made.fingerprint, fingerprint(&cert).unwrap());
        assert_eq!(made.fingerprint.len(), 64);
        assert!(fingerprints.insert(made.fingerprint));
        assert_eq!(made.expires, cert.not_after().to_string());
        let lasts = cert.not_before().diff(cert.not_after()).unwrap();
        assert_eq!(lasts.days, 730);
        let text = String::from_utf8(cert.to_text().unwrap()).unwrap();
        assert!(text.contains("TLS Web Client Authentication"), "{text}");
        assert!(text.contains("CA:FALSE"), "{text}");
    }
}
