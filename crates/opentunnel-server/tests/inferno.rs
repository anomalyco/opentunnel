//! Tests for Inferno deployment support: TLS PEM env config, systemd socket activation parsing, Unix stream
//! listeners with PROXY protocol v2 (TLS and HTTP), Inferno identity fallbacks, and blue/green `MESH_PORTS`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use opentunnel_server::clock::Clock;
use opentunnel_server::config::{Config, machine_id_from};
use opentunnel_server::mesh::{MESH_MAGIC, Mesh, MeshConfig, expand_dns_ports};
use opentunnel_server::net::{self, Listener, UNIX_PEER_PLACEHOLDER};
use opentunnel_server::{http, relay, tls};
use rustls_pki_types::ServerName;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    config: Config,
}

fn parse_config(args: &[&str]) -> Config {
    let mut full = vec!["opentunnel-server"];
    full.extend_from_slice(args);
    Cli::try_parse_from(full).unwrap().config
}

fn try_parse_config(args: &[&str]) -> Result<Config, clap::Error> {
    let mut full = vec!["opentunnel-server"];
    full.extend_from_slice(args);
    Cli::try_parse_from(full).map(|cli| cli.config)
}

fn self_signed(domain: &str) -> (String, String, rustls_pki_types::CertificateDer<'static>) {
    let certified = rcgen::generate_simple_self_signed(vec![domain.to_owned()]).unwrap();
    let cert_pem = certified.cert.pem();
    let cert_der = certified.cert.der().clone();
    let key_pem = certified.signing_key.serialize_pem();
    (cert_pem, key_pem, cert_der)
}

fn proxy_v2_ipv4(src: Ipv4Addr, src_port: u16, dst: Ipv4Addr, dst_port: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(28);
    out.extend_from_slice(b"\r\n\r\n\0\r\nQUIT\n");
    out.push(0x21); // v2, PROXY
    out.push(0x11); // AF_INET, STREAM
    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&src.octets());
    out.extend_from_slice(&dst.octets());
    out.extend_from_slice(&src_port.to_be_bytes());
    out.extend_from_slice(&dst_port.to_be_bytes());
    out
}

fn proxy_v2_ipv6(src: Ipv6Addr, src_port: u16, dst: Ipv6Addr, dst_port: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(52);
    out.extend_from_slice(b"\r\n\r\n\0\r\nQUIT\n");
    out.push(0x21); // v2, PROXY
    out.push(0x21); // AF_INET6, STREAM
    out.extend_from_slice(&36u16.to_be_bytes());
    out.extend_from_slice(&src.octets());
    out.extend_from_slice(&dst.octets());
    out.extend_from_slice(&src_port.to_be_bytes());
    out.extend_from_slice(&dst_port.to_be_bytes());
    out
}

fn client_hello(sni: &str) -> Vec<u8> {
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    let name = ServerName::try_from(sni.to_owned()).unwrap();
    let mut conn = rustls::ClientConnection::new(Arc::new(config), name).unwrap();
    let mut buf = Vec::new();
    while conn.wants_write() {
        conn.write_tls(&mut buf).unwrap();
    }
    buf
}

#[test]
fn tls_cert_and_key_pem_config() {
    opentunnel_server::install_crypto_provider();
    let (cert_pem, key_pem, _) = self_signed("opentunnel.xyz");

    let cfg = parse_config(&["--tls-cert-pem", &cert_pem, "--tls-key-pem", &key_pem]);
    let (loaded_cert, loaded_key) = cfg.configured_tls_certificate().unwrap().unwrap();
    let resolver = tls::ServerCertificate::default();
    resolver.install(&loaded_cert, &loaded_key).unwrap();
    assert!(resolver.is_installed());

    // Single-line base64-encoded PEMs and ACME JWK are decoded transparently.
    {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD;
        let cert_b64 = b64.encode(&cert_pem);
        let key_b64 = b64.encode(&key_pem);
        let jwk = r#"{"kty":"EC","crv":"P-256"}"#;
        let jwk_b64 = b64.encode(jwk);
        let b64_cfg = parse_config(&[
            "--tls-cert-pem",
            &cert_b64,
            "--tls-key-pem",
            &key_b64,
            "--acme-account-key-jwk",
            &jwk_b64,
        ]);
        assert_eq!(
            b64_cfg.configured_tls_certificate().unwrap(),
            Some((cert_pem.clone(), key_pem.clone()))
        );
        assert_eq!(
            b64_cfg.configured_acme_account_key_jwk().unwrap(),
            Some(jwk.to_owned())
        );
        let raw_jwk_cfg = parse_config(&["--acme-account-key-jwk", jwk]);
        assert_eq!(
            raw_jwk_cfg.configured_acme_account_key_jwk().unwrap(),
            Some(jwk.to_owned())
        );
        let bad_cfg = parse_config(&["--acme-account-key-jwk", "not!valid!base64"]);
        assert!(bad_cfg.configured_acme_account_key_jwk().is_err());
    }

    // One-sided and conflicting flags are rejected by clap.
    assert!(try_parse_config(&["--tls-cert-pem", &cert_pem]).is_err());
    assert!(try_parse_config(&["--tls-key-pem", &key_pem]).is_err());
    assert!(
        try_parse_config(&[
            "--tls-cert-pem",
            &cert_pem,
            "--tls-key-pem",
            &key_pem,
            "--tls-cert-file",
            "/etc/cert.pem",
            "--tls-key-file",
            "/etc/key.pem",
        ])
        .is_err()
    );

    // Empty key with non-empty cert is rejected at load time.
    let mut half = parse_config(&[]);
    half.tls_cert_pem = Some(cert_pem.clone());
    half.tls_key_pem = Some(String::new());
    assert!(half.configured_tls_certificate().is_err());

    // Both empty means unset (falls back to ACME/local issuer).
    let mut empty = parse_config(&[]);
    empty.tls_cert_pem = Some(String::new());
    empty.tls_key_pem = Some(String::new());
    assert!(empty.configured_tls_certificate().unwrap().is_none());

    // File-based config keeps working identically.
    let dir = tempfile::tempdir().unwrap();
    let cert_path = dir.path().join("cert.pem");
    let key_path = dir.path().join("key.pem");
    std::fs::write(&cert_path, &cert_pem).unwrap();
    std::fs::write(&key_path, &key_pem).unwrap();
    let file_cfg = parse_config(&[
        "--tls-cert-file",
        cert_path.to_str().unwrap(),
        "--tls-key-file",
        key_path.to_str().unwrap(),
    ]);
    assert_eq!(
        file_cfg.configured_tls_certificate().unwrap(),
        Some((cert_pem, key_pem))
    );
}

#[test]
fn parses_listen_fds_with_sd_semantics() {
    assert_eq!(net::parse_listen_fds(None, None, 42).unwrap(), None);
    assert_eq!(net::parse_listen_fds(Some(""), None, 42).unwrap(), None);
    assert_eq!(
        net::parse_listen_fds(Some("0"), Some("42"), 42).unwrap(),
        None
    );
    assert_eq!(net::parse_listen_fds(Some("2"), None, 42).unwrap(), Some(2));
    assert_eq!(
        net::parse_listen_fds(Some("2"), Some(""), 42).unwrap(),
        Some(2)
    );
    assert_eq!(
        net::parse_listen_fds(Some("2"), Some("42"), 42).unwrap(),
        Some(2)
    );
    assert_eq!(
        net::parse_listen_fds(Some("3"), Some("42"), 42).unwrap(),
        Some(3)
    );
    // Intended for a different process (e.g. parent): ignored.
    assert_eq!(
        net::parse_listen_fds(Some("2"), Some("99"), 42).unwrap(),
        None
    );
    // Only one socket or malformed values fail loudly.
    assert!(net::parse_listen_fds(Some("1"), Some("42"), 42).is_err());
    assert!(net::parse_listen_fds(Some("abc"), Some("42"), 42).is_err());
    assert!(net::parse_listen_fds(Some("2"), Some("nope"), 42).is_err());
}

#[test]
fn inferno_identity_fallbacks_preserve_fly_precedence() {
    assert_eq!(machine_id_from(None, None, None), None);
    assert_eq!(
        machine_id_from(None, Some("vultr-ewr-1001"), None).as_deref(),
        Some("vultr-ewr-1001")
    );
    assert_eq!(
        machine_id_from(None, Some("vultr-ewr-1001"), Some("blue")).as_deref(),
        Some("vultr-ewr-1001-blue")
    );
    assert_eq!(
        machine_id_from(Some("fly-abc"), Some("vultr-ewr-1001"), Some("green")).as_deref(),
        Some("fly-abc")
    );
    assert_eq!(
        machine_id_from(Some(""), Some("vultr-ewr-1001"), Some("")).as_deref(),
        Some("vultr-ewr-1001")
    );

    let inferno = parse_config(&[
        "--inferno-hostname",
        "vultr-ewr-1001",
        "--inferno-slot",
        "green",
        "--inferno-region",
        "ewr",
        "--inferno-mesh-ip",
        "10.22.1.5",
    ]);
    assert_eq!(
        inferno.resolved_machine_id().as_deref(),
        Some("vultr-ewr-1001-green")
    );
    assert_eq!(inferno.resolved_region(), "ewr");
    assert_eq!(
        inferno.resolved_private_ip(),
        Some("10.22.1.5".parse().unwrap())
    );

    let fly = parse_config(&[
        "--machine-id",
        "e82d1234",
        "--region",
        "iad",
        "--private-ip",
        "fdaa::1",
        "--inferno-hostname",
        "vultr-ewr-1001",
        "--inferno-slot",
        "blue",
        "--inferno-region",
        "ewr",
        "--inferno-mesh-ip",
        "10.22.1.5",
    ]);
    assert_eq!(fly.resolved_machine_id().as_deref(), Some("e82d1234"));
    assert_eq!(fly.resolved_region(), "iad");
    assert_eq!(fly.resolved_private_ip(), Some("fdaa::1".parse().unwrap()));
}

#[tokio::test]
async fn slot_port_selection_for_internal_and_metrics() {
    let blue = parse_config(&[
        "--internal-listen",
        "auto",
        "--inferno-mesh-ip",
        "10.22.1.5",
        "--inferno-slot",
        "blue",
        "--mesh-ports",
        "9000,9001",
        "--metrics-listen",
        "127.0.0.1:9091",
    ]);
    assert_eq!(
        blue.resolve_internal_listen().await.unwrap(),
        Some("10.22.1.5:9000".parse().unwrap())
    );
    assert_eq!(
        blue.resolved_metrics_listen().unwrap(),
        Some("127.0.0.1:9091".parse().unwrap())
    );

    let green = parse_config(&[
        "--internal-listen",
        "auto",
        "--inferno-mesh-ip",
        "10.22.1.5",
        "--inferno-slot",
        "green",
        "--mesh-ports",
        "9000,9001",
        "--metrics-listen",
        "127.0.0.1:9091",
    ]);
    assert_eq!(
        green.resolve_internal_listen().await.unwrap(),
        Some("10.22.1.5:9001".parse().unwrap())
    );
    assert_eq!(
        green.resolved_metrics_listen().unwrap(),
        Some("127.0.0.1:9092".parse().unwrap())
    );

    // Explicit unspecified address with MESH_PORTS also selects the slot's port and binds INFERNO_MESH_IP.
    let explicit_green = parse_config(&[
        "--internal-listen",
        "0.0.0.0:9000",
        "--inferno-mesh-ip",
        "10.23.2.9",
        "--inferno-slot",
        "green",
        "--mesh-ports",
        "9100,9101",
        "--metrics-listen",
        "off",
    ]);
    assert_eq!(
        explicit_green.resolve_internal_listen().await.unwrap(),
        Some("10.23.2.9:9101".parse().unwrap())
    );
    assert_eq!(explicit_green.resolved_metrics_listen().unwrap(), None);

    // Fly behavior unchanged when INFERNO_SLOT and MESH_PORTS are unset.
    let fly = parse_config(&[
        "--internal-listen",
        "[::]:9000",
        "--private-ip",
        "fdaa::2",
        "--metrics-listen",
        "[::]:9091",
    ]);
    assert_eq!(
        fly.resolve_internal_listen().await.unwrap(),
        Some("[fdaa::2]:9000".parse().unwrap())
    );
    assert_eq!(
        fly.resolved_metrics_listen().unwrap(),
        Some("[::]:9091".parse().unwrap())
    );

    // Error cases.
    let no_ip = parse_config(&["--internal-listen", "auto"]);
    assert!(no_ip.resolve_internal_listen().await.is_err());

    let bad_slot = parse_config(&[
        "--internal-listen",
        "auto",
        "--inferno-mesh-ip",
        "10.22.1.5",
        "--inferno-slot",
        "red",
    ]);
    assert!(bad_slot.resolve_internal_listen().await.is_err());

    let too_few_ports = parse_config(&[
        "--internal-listen",
        "auto",
        "--inferno-mesh-ip",
        "10.22.1.5",
        "--inferno-slot",
        "green",
        "--mesh-ports",
        "9000",
    ]);
    assert!(too_few_ports.resolve_internal_listen().await.is_err());

    let overflow = parse_config(&[
        "--inferno-slot",
        "green",
        "--metrics-listen",
        "127.0.0.1:65535",
    ]);
    assert!(overflow.resolved_metrics_listen().is_err());
}

#[test]
fn expands_mesh_dns_ports_and_skips_self() {
    let a: IpAddr = "10.22.1.1".parse().unwrap();
    let b: IpAddr = "10.22.1.2".parse().unwrap();
    let own: SocketAddr = "10.22.1.1:9000".parse().unwrap();

    // Unset MESH_PORTS: single port matching local listener.
    assert_eq!(
        expand_dns_ports([a, b, b], &[], 9000, Some(own)),
        vec!["10.22.1.2:9000".parse().unwrap()]
    );

    // MESH_PORTS=9000,9001: includes sibling slot on own IP, skips own (ip, port).
    assert_eq!(
        expand_dns_ports([a, b, a], &[9000, 9001], 9000, Some(own)),
        vec![
            "10.22.1.1:9001".parse().unwrap(),
            "10.22.1.2:9000".parse().unwrap(),
            "10.22.1.2:9001".parse().unwrap(),
        ]
    );
}

#[tokio::test]
async fn blue_and_green_link_on_same_ip_via_mesh_ports() {
    let blue_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let green_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let blue_addr = blue_listener.local_addr().unwrap();
    let green_addr = green_listener.local_addr().unwrap();
    let ports = vec![blue_addr.port(), green_addr.port()];

    let spawn_node = |name: &str, listener: TcpListener, addr: SocketAddr, ports: Vec<u16>| {
        let (mesh, _notices) = Mesh::new(
            name.to_owned(),
            "ewr".to_owned(),
            "shared-secret".to_owned(),
            Clock::system(),
            MeshConfig {
                dns: Some("127.0.0.1".to_owned()),
                ports,
                discovery: Duration::from_millis(50),
                ping: Duration::from_millis(200),
                dead: Duration::from_millis(1000),
                verify_address: true,
                ..MeshConfig::default()
            },
        );
        mesh.set_address(addr.to_string());
        let accepting = mesh.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, peer)) = listener.accept().await {
                let mesh = accepting.clone();
                tokio::spawn(async move {
                    let mut line = Vec::new();
                    let mut byte = [0u8; 1];
                    while stream.read_exact(&mut byte).await.is_ok() && byte[0] != b'\n' {
                        line.push(byte[0]);
                    }
                    let stream = tls::Replay::new(Vec::new(), stream);
                    if let Some(greeting) = line.strip_prefix(MESH_MAGIC) {
                        let greeting = String::from_utf8_lossy(greeting).into_owned();
                        let _ = mesh.accept(stream, &greeting, peer, ()).await;
                    }
                });
            }
        });
        tokio::spawn(mesh.clone().run());
        mesh
    };

    let blue = spawn_node(
        "vultr-ewr-1001-blue",
        blue_listener,
        blue_addr,
        ports.clone(),
    );
    let green = spawn_node("vultr-ewr-1001-green", green_listener, green_addr, ports);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !(blue.is_up("vultr-ewr-1001-green") && green.is_up("vultr-ewr-1001-blue")) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "blue and green did not link"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(blue.complete());
    assert!(green.complete());

    // Once green stops (steady state: only blue running on 127.0.0.1), blue's mesh remains complete.
    green.halt(false);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(blue.complete());
    blue.halt(false);
}

#[cfg(unix)]
#[tokio::test]
async fn unix_listener_tls_proxy_v2_and_http_health() {
    opentunnel_server::install_crypto_provider();
    let dir = tempfile::tempdir().unwrap();

    // 1. TLS path over UnixListener with PROXY v2 (IPv4) + full rustls handshake from PEM.
    let domain = "opentunnel.xyz";
    let (cert_pem, key_pem, cert_der) = self_signed(domain);
    let resolver = Arc::new(tls::ServerCertificate::default());
    resolver.install(&cert_pem, &key_pem).unwrap();
    let acceptor = tls::acceptor(resolver);

    let tls_path = dir.path().join("blue.tls.sock");
    let tls_listener = Listener::from(tokio::net::UnixListener::bind(&tls_path).unwrap());

    let expected_peer: SocketAddr = "203.0.113.42:54321".parse().unwrap();
    let server_task = tokio::spawn(async move {
        let (conn, peer) = tls_listener.accept().await.unwrap();
        assert_eq!(peer, UNIX_PEER_PLACEHOLDER);
        conn.tune();
        let accepted = relay::accept(conn, peer, true).await.unwrap();
        assert_eq!(accepted.peer, expected_peer);
        assert_eq!(accepted.sni, domain);
        let replay = tls::Replay::new(accepted.initial, accepted.stream);
        let mut tls_stream = acceptor.accept(replay).await.unwrap();
        let mut buf = [0u8; 4];
        tls_stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping");
        tls_stream.write_all(b"pong").await.unwrap();
        tls_stream.shutdown().await.unwrap();
    });

    let mut raw = tokio::net::UnixStream::connect(&tls_path).await.unwrap();
    raw.write_all(&proxy_v2_ipv4(
        Ipv4Addr::new(203, 0, 113, 42),
        54321,
        Ipv4Addr::new(198, 51, 100, 1),
        443,
    ))
    .await
    .unwrap();

    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert_der).unwrap();
    let client_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(client_cfg));
    let mut tls_client = connector
        .connect(ServerName::try_from(domain).unwrap(), raw)
        .await
        .unwrap();
    tls_client.write_all(b"ping").await.unwrap();
    let mut reply = [0u8; 4];
    tls_client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"pong");
    server_task.await.unwrap();

    // 2. PROXY v2 IPv6 on a UnixStream pair for a tunnel SNI, and rejection when PROXY header is missing.
    let (mut c, s) = tokio::net::UnixStream::pair().unwrap();
    let v6_src: Ipv6Addr = "2001:db8::99".parse().unwrap();
    let mut payload = proxy_v2_ipv6(v6_src, 44444, "2001:db8::1".parse().unwrap(), 443);
    payload.extend_from_slice(&client_hello("api.abcdefghijkl.opentunnel.xyz"));
    c.write_all(&payload).await.unwrap();
    let accepted = relay::accept(s, UNIX_PEER_PLACEHOLDER, true).await.unwrap();
    assert_eq!(accepted.peer, SocketAddr::new(IpAddr::V6(v6_src), 44444));
    assert_eq!(accepted.sni, "api.abcdefghijkl.opentunnel.xyz");

    let (mut c, s) = tokio::net::UnixStream::pair().unwrap();
    c.write_all(&client_hello("api.abcdefghijkl.opentunnel.xyz"))
        .await
        .unwrap();
    assert!(relay::accept(s, UNIX_PEER_PLACEHOLDER, true).await.is_err());

    // 3. HTTP path over UnixListener: GET /health -> 200 OK, GET /foo -> 301 redirect to HTTPS.
    let http_path = dir.path().join("blue.sock");
    let http_listener = Listener::from(tokio::net::UnixListener::bind(&http_path).unwrap());
    let http_task = tokio::spawn(async move {
        for _ in 0..2 {
            let (conn, _) = http_listener.accept().await.unwrap();
            tokio::spawn(http::serve_redirect(domain.to_owned(), conn));
        }
    });

    let mut h = tokio::net::UnixStream::connect(&http_path).await.unwrap();
    h.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    h.read_to_string(&mut resp).await.unwrap();
    assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "got: {resp}");

    let mut r = tokio::net::UnixStream::connect(&http_path).await.unwrap();
    r.write_all(b"GET /install HTTP/1.1\r\nHost: opentunnel.xyz\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    r.read_to_string(&mut resp).await.unwrap();
    assert!(resp.starts_with("HTTP/1.1 301 "), "got: {resp}");
    assert!(
        resp.to_ascii_lowercase()
            .contains("location: https://opentunnel.xyz/install\r\n"),
        "got: {resp}"
    );
    http_task.await.unwrap();
}
