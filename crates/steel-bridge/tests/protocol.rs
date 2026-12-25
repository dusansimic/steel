//! Whole conversations with a real WebSocket client.

mod common;

use std::sync::Mutex;

use common::*;
use serde_json::{Value, json};
use steel_bridge::{Answer, Failed, Purpose};

fn error(operation: &str, status: u16) -> String {
    format!(r#"{{"operation":"{operation}","status":{status}}}"#)
}

#[test]
fn login_conversation() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();

    let greeting: Value = serde_json::from_str(&page.greeting).unwrap();
    let os_version = greeting["payload"]["osVersion"].as_str().unwrap();
    let os_arch = greeting["payload"]["osArch"].as_str().unwrap();
    assert!(["amd64", "aarch64"].contains(&os_arch));
    assert_eq!(
        page.greeting,
        format!(
            "{{\"operation\":\"ON_OPEN_EVENT\",\"status\":0,\"payload\":{{\"appName\":\"SmartBox\",\
             \"appVersion\":\"2.0.0\",\"appBuild\":1,\"osName\":\"Linux\",\
             \"osVersion\":\"{os_version}\",\"osArch\":\"{os_arch}\"}}}}"
        )
    );

    assert_eq!(
        page.ask(&get_info()),
        r#"{"operation":"GET_INFO","status":0,"payload":{}}"#
    );
    assert_eq!(
        page.ask(&json!({"operation": "GET_PROVIDERS"})),
        "{\"operation\":\"GET_PROVIDERS\",\"status\":0,\"payload\":{\"providers\":\
         [{\"id\":3,\"name\":\"Ministarstvo unutrašnjih poslova CA\"}]}}"
    );
    assert_eq!(
        page.ask(&get_terminals()),
        format!(
            r#"{{"operation":"GET_TERMINALS","status":0,"payload":{{"terminals":[{{"id":0,"name":"{READER}"}}]}}}}"#
        )
    );
    let certificates = page.ask(&get_certificates(""));
    let alias = serde_json::from_str::<Value>(&certificates).unwrap()["payload"]["certificates"][0]
        ["alias"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(alias.len(), 32);
    // The name has no number: the common name of a real card contains the JMBG.
    assert!(
        certificates
            == format!(
                "{{\"operation\":\"GET_CERTIFICATES\",\"status\":0,\"payload\":{{\"certificates\":\
                 [{{\"alias\":\"{alias}\",\"name\":\"Милица Петровић\"}}]}}}}"
            )
    );

    page.send(&sign_xml(&alias, "", LOGIN).to_string());
    let request = bridge.confirm();
    assert_eq!(request.purpose, Purpose::Login);
    assert_eq!(request.xml, LOGIN);
    assert_eq!(request.origin, ORIGIN);
    assert_eq!(request.terminal, READER);
    assert!(request.holder == "Милица Петровић");
    let signed = String::from_utf8(signed_document(&page.receive())).unwrap();
    assert!(signed.starts_with(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?><envelopaEPrijave><timestamp>"
    ));
    assert!(signed.ends_with("</Signature></envelopaEPrijave>"));

    assert_eq!(
        page.ask(&get_info()),
        format!(
            r#"{{"operation":"GET_INFO","status":0,"payload":{{"terminalId":0,"providerId":3,"certificateId":"{alias}"}}}}"#
        )
    );
    let mut other = get_info();
    other["input"]["sbSession"] = json!("00000000-0000-0000-0000-000000000000");
    assert_eq!(
        page.ask(&other),
        r#"{"operation":"GET_INFO","status":0,"payload":{}}"#
    );
    bridge.assert_quiet();
}

#[test]
fn each_tax_form_signature_has_its_own_dialog() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    for _ in 0..2 {
        page.send(&sign_xml(&alias, "", TAX_FORM).to_string());
        let request = bridge.confirm();
        let name = "PP-OPO".to_owned();
        assert_eq!(request.purpose, Purpose::TaxForm { name });
        assert_eq!(request.xml, TAX_FORM);
        signed_document(&page.receive());
    }
    bridge.assert_quiet();
}

#[test]
fn identifiers_are_numbers_or_text() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    page.ask(&get_info());
    let number = page.ask(&get_terminals());
    let text = page.ask(&json!({"operation": "GET_TERMINALS", "input": {"providerId": "3"}}));
    assert_eq!(number, text);
    let number = page.ask(&get_certificates(""));
    let text = page.ask(&json!({"operation": "GET_CERTIFICATES", "input": {"terminalId": "0"}}));
    assert!(number == text && number.contains(r#""status":0"#));
}

#[test]
fn signs_without_a_certificate_list() {
    let bridge = Bridge::start();
    let alias = bridge.connect().choose_certificate();
    let mut page = bridge.connect();
    page.ask(&get_info());
    page.send(&sign_xml(&alias, "", LOGIN).to_string());
    bridge.confirm();
    signed_document(&page.receive());
}

#[test]
fn error_codes() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    let op = |operation: &str, input: Value| json!({"operation": operation, "input": input});

    // 1003: GET_INFO comes first.
    for operation in [
        "GET_PROVIDERS",
        "GET_TERMINALS",
        "GET_CERTIFICATES",
        "GET_SIGNED_XML",
    ] {
        assert_eq!(page.ask(&op(operation, json!({}))), error(operation, 1003));
    }

    // 1002 for GET_INFO.
    for input in [
        json!({}),
        json!({"sbSession": SESSION}),
        json!({"host": "h"}),
        json!({"sbSession": "not a UUID", "host": "h"}),
        json!({"sbSession": 7, "host": "h"}),
    ] {
        assert_eq!(page.ask(&op("GET_INFO", input)), error("GET_INFO", 1002));
    }
    page.ask(&get_info());

    for (operation, input, status) in [
        ("GET_TERMINALS", json!({}), 1002),
        ("GET_TERMINALS", json!({"providerId": -1}), 1004),
        ("GET_TERMINALS", json!({"providerId": "x"}), 1001),
        ("GET_CERTIFICATES", json!({}), 1002),
        ("GET_CERTIFICATES", json!({"terminalId": -1}), 1005),
        // Long texts.
        ("GET_TERMINALS", json!({"providerId": "0".repeat(65)}), 1001),
        (
            "GET_CERTIFICATES",
            json!({"terminalId": "0".repeat(65)}),
            1001,
        ),
        (
            "GET_SIGNED_XML",
            json!({"certificate": {"alias": "a".repeat(65)}, "xml": "PGEvPg"}),
            1001,
        ),
        // The page did not ask for the readers yet.
        ("GET_CERTIFICATES", json!({"terminalId": 0}), 1400),
        ("GET_SIGNED_XML", json!({"xml": "PGEvPg"}), 1006),
        (
            "GET_SIGNED_XML",
            json!({"certificate": {}, "xml": "PGEvPg"}),
            1006,
        ),
        (
            "GET_SIGNED_XML",
            json!({"certificate": {"alias": "a"}}),
            1002,
        ),
        ("GET_SIGNED_XML", json!({"certificate": "a"}), 1001),
        (
            "GET_SIGNED_XML",
            json!({"certificate": {"alias": "a"}, "xml": 5}),
            1001,
        ),
    ] {
        let message = op(operation, input);
        assert_eq!(page.ask(&message), error(operation, status), "{message}");
    }
    assert_eq!(
        page.ask(&json!({"operation": "GET_TERMINALS", "input": "3"})),
        error("GET_TERMINALS", 1001)
    );

    // Another provider has no cards.
    assert_eq!(
        page.ask(&op("GET_TERMINALS", json!({"providerId": 1}))),
        r#"{"operation":"GET_TERMINALS","status":0,"payload":{"terminals":[]}}"#
    );

    let alias = bridge.connect().choose_certificate();
    // 1500: a wrong alias, a wrong document, no dialog.
    for message in [
        sign_xml("00", "", LOGIN),
        sign_xml(&alias, "", "<a>"),
        sign_xml(&alias, "", "<!DOCTYPE a><a/>"),
        op(
            "GET_SIGNED_XML",
            json!({"certificate": {"alias": alias}, "xml": "***"}),
        ),
    ] {
        assert_eq!(page.ask(&message), error("GET_SIGNED_XML", 1500));
    }
    bridge.assert_quiet();

    // 1500: the user cancels, the card fails, or the application drops the reply.
    for answer in [Some(Answer::Cancelled), Some(Answer::Failed), None] {
        page.send(&sign_xml(&alias, "", LOGIN).to_string());
        let (_, reply) = bridge.sign_request();
        match answer {
            Some(answer) => reply.send(answer),
            None => drop(reply),
        }
        assert_eq!(page.receive(), error("GET_SIGNED_XML", 1500));
    }

    // 1300 and 1400: the card service fails.
    page.ask(&get_terminals());
    *bridge.cards.certificates.lock().unwrap() = Err(Failed);
    assert_eq!(
        page.ask(&get_certificates("")),
        error("GET_CERTIFICATES", 1400)
    );
    *bridge.cards.terminals.lock().unwrap() = Err(Failed);
    assert_eq!(page.ask(&get_terminals()), error("GET_TERMINALS", 1300));
    bridge.assert_quiet();
}

#[test]
fn a_damaged_certificate_is_not_offered() {
    let bridge = Bridge::start();
    *bridge.cards.certificates.lock().unwrap() = Ok(vec![vec![1, 2, 3]]);
    let mut page = bridge.connect();
    page.ask(&get_info());
    page.ask(&get_terminals());
    assert_eq!(
        page.ask(&get_certificates("")),
        r#"{"operation":"GET_CERTIFICATES","status":0,"payload":{"certificates":[]}}"#
    );
}

#[test]
fn an_unknown_operation_gets_an_error_and_an_event() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    // Only letters go to the application and back.
    assert_eq!(
        page.ask(&json!({"operation": "GET_PUK<1234>", "input": {"pin": "1234"}})),
        error("GET_PUK", 1001)
    );
    assert!(matches!(bridge.event(), Event::Unknown(name) if name == "GET_PUK"));

    // No reply to a text that is not a message. The connection stays.
    for text in ["hello", "[1]", "{}", r#"{"operation":5}"#] {
        page.send(text);
    }
    assert_eq!(
        page.ask(&get_info()),
        r#"{"operation":"GET_INFO","status":0,"payload":{}}"#
    );
}

#[test]
fn only_one_dialog_at_a_time() {
    let bridge = Bridge::start();
    let mut first = bridge.connect();
    let alias = first.choose_certificate();
    let mut second = bridge.connect();
    second.ask(&get_info());

    first.send(&sign_xml(&alias, "", LOGIN).to_string());
    let (request, reply) = bridge.sign_request();
    for page in [&mut first, &mut second] {
        assert_eq!(
            page.ask(&sign_xml(&alias, "", TAX_FORM)),
            error("GET_SIGNED_XML", 1500)
        );
    }
    bridge.assert_quiet();
    // A page without a dialog can use the card.
    let mut third = bridge.connect();
    third.ask(&get_info());
    assert!(third.ask(&get_terminals()).contains(r#""status":0"#));

    let signature = bridge.cards.sign_with_card(&request);
    reply.send(Answer::Signed(signature));
    signed_document(&first.receive());

    second.send(&sign_xml(&alias, "", TAX_FORM).to_string());
    bridge.confirm();
    signed_document(&second.receive());
}

#[test]
fn a_disconnect_closes_the_dialog() {
    let bridge = Bridge::start();
    for close in [Page::close, Page::vanish] {
        let mut page = bridge.connect();
        let alias = page.choose_certificate();
        page.send(&sign_xml(&alias, "", LOGIN).to_string());
        let (_, reply) = bridge.sign_request();
        assert!(!reply.is_cancelled());
        close(page);
        assert!(matches!(bridge.event(), Event::Cancelled));
        assert!(reply.is_cancelled());
        // A late answer has no effect.
        reply.send(Answer::Signed(vec![0; 256]));
    }
    // The next page can sign.
    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    page.send(&sign_xml(&alias, "", LOGIN).to_string());
    bridge.confirm();
    signed_document(&page.receive());
    bridge.assert_quiet();
}

/// The thread of the connection must see the end of the page. Thus it does not
/// wait for a card while the dialog is open.
#[test]
fn a_pending_signature_does_not_wait_for_the_card() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    page.send(&sign_xml(&alias, "", LOGIN).to_string());
    let (_, reply) = bridge.sign_request();

    // Each call to the card would now wait without end.
    let terminals = bridge.cards.terminals.lock().unwrap();
    let certificates = bridge.cards.certificates.lock().unwrap();
    assert_eq!(page.ask(&get_terminals()), error("GET_TERMINALS", 1300));
    assert_eq!(
        page.ask(&get_certificates("")),
        error("GET_CERTIFICATES", 1400)
    );
    page.vanish();
    assert!(matches!(bridge.event(), Event::Cancelled));
    assert!(reply.is_cancelled());
    drop((terminals, certificates));
}

#[test]
fn a_new_session_closes_the_dialog() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    page.send(&sign_xml(&alias, "", LOGIN).to_string());
    let (request, reply) = bridge.sign_request();
    // The same session again changes nothing.
    page.ask(&get_info());
    bridge.assert_quiet();
    assert!(!reply.is_cancelled());

    let mut info = get_info();
    info["input"]["sbSession"] = "00000000-0000-4000-8000-000000000001".into();
    assert!(
        page.ask(&info)
            .contains(r#""operation":"GET_INFO","status":0"#)
    );
    assert!(matches!(bridge.event(), Event::Cancelled));
    assert!(reply.is_cancelled());

    // The late answer of the old dialog does not reach the new session.
    reply.send(Answer::Signed(bridge.cards.sign_with_card(&request)));
    std::thread::sleep(std::time::Duration::from_millis(200));
    let providers = page.ask(&json!({"operation": "GET_PROVIDERS"}));
    assert!(providers.contains("GET_PROVIDERS"), "{providers}");

    page.send(&sign_xml(&alias, "", TAX_FORM).to_string());
    bridge.confirm();
    signed_document(&page.receive());
}

/// The reply to `GET_INFO` repeats the alias, so a long or unknown one must not
/// reach it. A large reply that the page does not read would hold the thread.
#[test]
fn a_page_that_does_not_read_cannot_keep_the_dialog() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    page.send(&sign_xml(&alias, "", LOGIN).to_string());
    let (_, reply) = bridge.sign_request();

    // The page reads nothing until the dialog is closed.
    let long = "a".repeat(12 << 20);
    let mut info = get_info();
    info["input"]["sbSession"] = "00000000-0000-4000-8000-000000000001".into();
    let started = std::time::Instant::now();
    page.send(&sign_xml(&long, "", LOGIN).to_string());
    page.send(&get_info().to_string());
    page.send(&info.to_string());
    assert!(matches!(bridge.event(), Event::Cancelled));
    assert!(reply.is_cancelled());
    assert!(started.elapsed() < std::time::Duration::from_secs(4));

    assert_eq!(page.receive(), error("GET_SIGNED_XML", 1001));
    let same = page.receive();
    assert!(same.contains(&alias) && same.len() < 200, "{same}");
}

#[test]
fn only_a_known_alias_is_remembered() {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    page.choose_certificate();
    assert_eq!(
        page.ask(&sign_xml("unknown", "", LOGIN)),
        error("GET_SIGNED_XML", 1500)
    );
    let info = page.ask(&get_info());
    assert!(!info.contains("certificateId"), "{info}");
}

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let line = format!("{}: {}", record.target(), record.args());
        LOG.lock().unwrap().push(line);
    }

    fn flush(&self) {}
}

#[test]
fn the_pin_of_the_page_goes_nowhere() {
    const PIN: &str = "86420975";
    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let bridge = Bridge::start();
    // A refused connection, so that the log surely has a line.
    let address = format!("127.0.0.1:{}", bridge.server.port());
    handshake(&address, &[("Host", &address)]);

    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    let mut seen = vec![
        page.ask(&get_certificates(PIN)),
        page.ask(&json!({"operation": "NEW", "input": {"pin": PIN}})),
        page.ask(&json!({"operation": "GET_CERTIFICATES", "input": {"pin": PIN}})),
        page.ask(
            &json!({"operation": "GET_SIGNED_XML", "input": {"pin": PIN, "certificate": PIN}}),
        ),
    ];
    let Event::Unknown(name) = bridge.event() else {
        panic!("expected the unknown operation");
    };
    seen.push(name);
    page.send(&format!("not JSON {PIN}"));
    page.send(&sign_xml(&alias, PIN, LOGIN).to_string());
    let (request, reply) = bridge.sign_request();
    seen.push(format!("{request:?} {reply:?} {:?}", request.purpose));
    reply.send(Answer::Cancelled);
    seen.push(page.receive());
    page.close();
    drop(bridge);

    let log = LOG.lock().unwrap();
    assert!(log.iter().any(|line| line.starts_with("steel_bridge")));
    for text in seen.iter().chain(log.iter()) {
        assert!(!text.contains(PIN));
        // Nor the whole message, which tungstenite would write at trace level.
        assert!(!text.contains("GET_SIGNED_XML\",\"input"));
    }
    assert!(log::STATIC_MAX_LEVEL <= log::LevelFilter::Debug);
}
