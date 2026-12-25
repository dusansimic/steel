//! Ports, origins and the life of connections.

mod common;

use std::io::Read;
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use common::*;
use steel_bridge::{Config, Server};

const SWITCHING: &str = "HTTP/1.1 101 Switching Protocols";
const FORBIDDEN: &str = "HTTP/1.1 403 Forbidden";

#[test]
fn only_the_portal_can_connect() {
    let bridge = Bridge::start();
    let port = bridge.server.port();
    let address = format!("127.0.0.1:{port}");
    let status = |headers: &[(&str, &str)]| handshake(&address, headers);
    let host = ("Host", address.as_str());

    assert_eq!(status(&[host, ("Origin", ORIGIN)]), SWITCHING);
    assert_eq!(status(&[host]), FORBIDDEN);
    for origin in [
        "null",
        "",
        "https://example.com",
        "http://eporezi.purs.gov.rs",
        "https://eporezi.purs.gov.rs.example.com",
        "https://eporezi.purs.gov.rs:443",
        "https://eporezi.purs.gov.rs/",
        "https://EPOREZI.purs.gov.rs",
        TEST_ORIGIN,
    ] {
        assert_eq!(status(&[host, ("Origin", origin)]), FORBIDDEN, "{origin}");
    }
    assert_eq!(
        status(&[host, ("Origin", ORIGIN), ("Origin", ORIGIN)]),
        FORBIDDEN
    );
    assert_eq!(
        status(&[host, ("Origin", ORIGIN), ("Origin", "null")]),
        FORBIDDEN
    );
}

#[test]
fn only_a_loopback_host_name_is_permitted() {
    let bridge = Bridge::start();
    let port = bridge.server.port();
    let address = format!("127.0.0.1:{port}");
    let status = |host: &str| handshake(&address, &[("Host", host), ("Origin", ORIGIN)]);

    for host in [
        format!("localhost:{port}"),
        format!("LocalHost:{port}"),
        format!("127.0.0.1:{port}"),
        format!("[::1]:{port}"),
    ] {
        assert_eq!(status(&host), SWITCHING, "{host}");
    }
    // DNS rebinding: the name of another site points to the loopback address.
    for host in [
        format!("attacker.example:{port}"),
        format!("eporezi.purs.gov.rs:{port}"),
        "localhost".to_owned(),
        "localhost:1".to_owned(),
        format!("127.0.0.2:{port}"),
    ] {
        assert_eq!(status(&host), FORBIDDEN, "{host}");
    }
    let two = [
        ("Host", address.as_str()),
        ("Host", address.as_str()),
        ("Origin", ORIGIN),
    ];
    assert_ne!(handshake(&address, &two), SWITCHING);
    assert_ne!(handshake(&address, &[("Origin", ORIGIN)]), SWITCHING);
}

#[test]
fn the_test_portal_needs_the_flag() {
    let bridge = Bridge::with(&Config {
        ports: vec![0],
        test_portal: true,
    });
    let address = format!("127.0.0.1:{}", bridge.server.port());
    for (origin, status) in [
        (ORIGIN, SWITCHING),
        (TEST_ORIGIN, SWITCHING),
        ("https://example.com", FORBIDDEN),
    ] {
        let headers = [("Host", address.as_str()), ("Origin", origin)];
        assert_eq!(handshake(&address, &headers), status);
    }
}

#[test]
fn listens_on_both_loopback_addresses() {
    let bridge = Bridge::start();
    let port = bridge.server.port();
    // A container can lack the IPv6 loopback address.
    if TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_err() {
        return;
    }
    let host = format!("[::1]:{port}");
    let headers = [("Host", host.as_str()), ("Origin", ORIGIN)];
    assert_eq!(handshake(&host, &headers), SWITCHING);
}

#[test]
fn the_default_ports_are_those_of_the_web_page() {
    let config = Config::default();
    assert_eq!(config.ports, [17165, 20806, 65097]);
    assert!(!config.test_portal);
}

#[test]
fn a_port_in_use_gives_the_next_one() {
    let busy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let busy_port = busy.local_addr().unwrap().port();
    let bridge = Bridge::with(&Config {
        ports: vec![busy_port, 0],
        test_portal: false,
    });
    assert_ne!(bridge.server.port(), busy_port);
    assert!(!bridge.server.is_preferred_port());
    bridge.connect().close();

    let only_busy = Config {
        ports: vec![busy_port],
        test_portal: false,
    };
    assert!(Server::start(&only_busy, cards().0).is_err());
    assert!(Bridge::start().server.is_preferred_port());
}

/// Another program on `::1` would get the connections to `localhost`.
#[test]
fn a_port_in_use_on_ipv6_is_in_use() {
    let Ok(busy) = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)) else {
        return;
    };
    let config = Config {
        ports: vec![busy.local_addr().unwrap().port()],
        test_portal: false,
    };
    assert!(Server::start(&config, cards().0).is_err());
}

#[test]
fn stop_frees_the_port_and_ends_the_connections() {
    let bridge = Bridge::start();
    let port = bridge.server.port();
    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    page.send(&sign_xml(&alias, "", LOGIN).to_string());
    let (_, reply) = bridge.sign_request();
    // A connection in the middle of its handshake.
    let _silent = TcpStream::connect(("127.0.0.1", port)).unwrap();
    std::thread::sleep(Duration::from_millis(100));

    let started = Instant::now();
    let Bridge { server, cards, .. } = bridge;
    server.stop();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(reply.is_cancelled());
    assert!(page.is_closed());

    let config = Config {
        ports: vec![port],
        test_portal: false,
    };
    let server = Server::start(&config, cards).unwrap();
    assert!(server.is_preferred_port());
    Page::open(port).close();
}

/// The card must not get the PIN while the server waits for its threads.
#[test]
fn a_stop_cancels_before_the_threads_end() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    page.send(&sign_xml(&alias, "", LOGIN).to_string());
    let (_, reply) = bridge.sign_request();

    // The thread of this connection is busy and cannot cancel.
    let cards = bridge.cards.clone();
    let gate = cards.gate.lock().unwrap();
    page.send(r#"{"operation":"HOLD"}"#);
    assert!(matches!(bridge.event(), Event::Unknown(_)));
    assert!(!reply.is_cancelled());

    let Bridge { server, .. } = bridge;
    let stop = std::thread::spawn(|| server.stop());
    let started = Instant::now();
    while !reply.is_cancelled() {
        assert!(started.elapsed() < PATIENCE);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!stop.is_finished());
    drop(gate);
    stop.join().unwrap();
}

/// Browsers connect in advance and then send nothing.
#[test]
fn an_empty_connection_is_not_a_problem() {
    let bridge = Bridge::start();
    let port = bridge.server.port();
    drop(TcpStream::connect(("127.0.0.1", port)).unwrap());

    let mut silent = TcpStream::connect(("127.0.0.1", port)).unwrap();
    silent.set_read_timeout(Some(PATIENCE)).unwrap();
    let started = Instant::now();
    bridge.connect().close();
    // The server ends it after the time limit of the handshake.
    assert_eq!(silent.read(&mut [0]).unwrap(), 0);
    assert!(started.elapsed() >= Duration::from_secs(4));
    bridge.assert_quiet();
}

#[test]
fn the_number_of_connections_has_a_limit() {
    let bridge = Bridge::start();
    let address = format!("127.0.0.1:{}", bridge.server.port());
    let headers = [("Host", address.as_str()), ("Origin", ORIGIN)];
    let mut pages: Vec<Page> = (0..16).map(|_| bridge.connect()).collect();
    assert_eq!(handshake(&address, &headers), "");

    // A free place can be used again.
    pages.pop().unwrap().close();
    let deadline = Instant::now() + PATIENCE;
    while handshake(&address, &headers) != SWITCHING {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_message_that_is_too_large_ends_the_connection() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    let large = "x".repeat(16 * 1024 * 1024 + 1);
    // The server can end the connection before all bytes are sent.
    let _ = page.try_send(&large);
    assert!(page.is_closed());
    bridge.connect().close();
}
