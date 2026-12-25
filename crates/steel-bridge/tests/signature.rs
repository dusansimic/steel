//! The signature, checked by `xmlsec1`, an implementation that is not ours.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::*;
use steel_bridge::{Answer, Purpose};

const LAST_SIGNATURE: &str = "/*/*[local-name()='Signature'][last()]";

/// A directory for the files of one test.
fn directory(test: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    fs::create_dir_all(&directory).unwrap();
    directory
}

fn pem(certificate: &[u8]) -> String {
    let base64 = STANDARD.encode(certificate);
    let lines: Vec<&str> = base64
        .as_bytes()
        .chunks(64)
        .map(|line| std::str::from_utf8(line).unwrap())
        .collect();
    format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        lines.join("\n")
    )
}

/// `xmlsec1` uses the certificate in the document and trusts only `certificate`.
fn verifies(directory: &Path, document: &[u8], certificate: &[u8]) -> bool {
    let trusted = directory.join("certificate.pem");
    let signed = directory.join("signed.xml");
    fs::write(&trusted, pem(certificate)).unwrap();
    fs::write(&signed, document).unwrap();
    let output = Command::new("xmlsec1")
        .args(["--verify", "--node-xpath", LAST_SIGNATURE, "--trusted-pem"])
        .arg(&trusted)
        .arg(&signed)
        .output()
        .expect("xmlsec1 runs");
    if !output.status.success() {
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
    }
    output.status.success()
}

/// Signs through the bridge with the virtual card. Returns the signed document,
/// the certificate and the purpose that the user saw.
fn sign(xml: &str) -> (Vec<u8>, Vec<u8>, Purpose) {
    let bridge = Bridge::start();
    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    page.send(&sign_xml(&alias, "", xml).to_string());
    let request = bridge.confirm();
    (
        signed_document(&page.receive()),
        request.certificate,
        request.purpose,
    )
}

fn changed(document: &[u8], from: &str, to: &str) -> Vec<u8> {
    let text = String::from_utf8(document.to_vec()).unwrap();
    assert!(text.contains(from), "{from}");
    text.replacen(from, to, 1).into_bytes()
}

#[test]
fn xmlsec_accepts_a_login_and_rejects_a_change() {
    let directory = directory("login");
    let (document, certificate, _) = sign(LOGIN);
    assert!(verifies(&directory, &document, &certificate));
    for (from, to) in [
        ("<timestamp>1798196400", "<timestamp>1798196401"),
        ("<envelopaEPrijave>", "<envelopaEPrijave extra=\"1\">"),
        ("</timestamp>", "</timestamp><added/>"),
        ("<DigestValue>", "<DigestValue>AAAA"),
    ] {
        let tampered = changed(&document, from, to);
        assert!(!verifies(&directory, &tampered, &certificate), "{to}");
    }
}

#[test]
fn the_signature_has_the_expected_form() {
    let (document, certificate, _) = sign("<a/>");
    let document = String::from_utf8(document).unwrap();
    let between = |start: &str, end: &str| {
        let from = document.find(start).expect(start) + start.len();
        &document[from..from + document[from..].find(end).expect(end)]
    };
    let digest = between("<DigestValue>", "<");
    let signature = between("<SignatureValue>", "<");
    let serial = between("<X509SerialNumber>", "<");
    assert_eq!(serial, "1002");
    assert!(
        document
            == format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?><a>\
                 <Signature xmlns=\"http://www.w3.org/2000/09/xmldsig#\"><SignedInfo>\
                 <CanonicalizationMethod Algorithm=\"http://www.w3.org/TR/2001/REC-xml-c14n-20010315\"/>\
                 <SignatureMethod Algorithm=\"http://www.w3.org/2001/04/xmldsig-more#rsa-sha256\"/>\
                 <Reference URI=\"\"><Transforms>\
                 <Transform Algorithm=\"http://www.w3.org/2000/09/xmldsig#enveloped-signature\"/>\
                 </Transforms><DigestMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#sha256\"/>\
                 <DigestValue>{digest}</DigestValue></Reference></SignedInfo>\
                 <SignatureValue>{signature}</SignatureValue><KeyInfo><X509Data>\
                 <X509Certificate>{}</X509Certificate><X509IssuerSerial>\
                 <X509IssuerName>CN=Милица Петровић,\
                 2.5.4.42=#0c0cd09cd0b8d0bbd0b8d186d0b0,\
                 2.5.4.4=#0c10d09fd0b5d182d180d0bed0b2d0b8d19b,\
                 OU=Steel virtual card,O=Steel test,C=RS</X509IssuerName>\
                 <X509SerialNumber>{serial}</X509SerialNumber></X509IssuerSerial>\
                 <X509SubjectName>CN=Милица Петровић, GIVENNAME=Милица, SURNAME=Петровић, \
                 OU=Steel virtual card, O=Steel test, C=RS</X509SubjectName>\
                 </X509Data></KeyInfo></Signature></a>",
                STANDARD.encode(&certificate)
            )
    );
}

/// All the things that canonicalization changes or keeps.
const DIFFICULT: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n\
<!-- before --><?before data?>\r\n\
<ns1:envelopaEPrijave xmlns:ns1=\"http://pid.purs.gov.rs\" xmlns=\"urn:default\" \
    xmlns:unused=\"urn:unused\" xml:lang=\"sr\" xml:space=\"preserve\" z=\"2\" a=\"1\">\r\n\
  <!-- inside -->\r\n\
  <deklaracijaZaglavlje xmlns=\"\"><xmlPath>ППДГ-3Р</xmlPath></deklaracijaZaglavlje>\r\n\
  <ns1:ime атрибут=\"Đorđe\t&#10;&#13;&#9;\r\n&quot;'&lt;&gt;&amp;\">Čedomir Šćepanović Жарко</ns1:ime>\r\n\
  <cdata><![CDATA[1 < 2 && 3 > 2 ]]]]><![CDATA[>]]></cdata>\r\n\
  <refs>&#13;&#x10FFFF;&#x202E;&#xA0;</refs>\r\n\
  <nested xmlns=\"\"><x:y xmlns:x=\"urn:x\" x:k=\"v\"/><empty></empty></nested>\r\n\
</ns1:envelopaEPrijave>\r\n\
<?after?><!-- after -->\r\n";

#[test]
fn xmlsec_accepts_a_document_with_difficult_content() {
    let directory = directory("difficult");
    let (document, certificate, purpose) = sign(DIFFICULT);
    // The instructions and declarations make it no tax form.
    assert_eq!(purpose, Purpose::Unknown);
    assert!(verifies(&directory, &document, &certificate));
    for (from, to) in [
        ("Жарко", "Жарка"),
        ("ППДГ-3Р", "ППДГ-4Р"),
        ("xml:lang=\"sr\"", "xml:lang=\"en\""),
    ] {
        let tampered = changed(&document, from, to);
        assert!(!verifies(&directory, &tampered, &certificate), "{to}");
    }
}

/// The verifier keeps the earlier signature in the digest, as we do.
#[test]
fn a_second_signature_covers_the_first() {
    let directory = directory("second");
    let (once, _, _) = sign(TAX_FORM);
    let once = String::from_utf8(once).unwrap();
    let (twice, certificate, purpose) = sign(&once);
    let name = "PP-OPO".to_owned();
    assert_eq!(purpose, Purpose::TaxForm { name });
    assert_eq!(
        String::from_utf8_lossy(&twice)
            .matches("<SignatureValue>")
            .count(),
        2
    );
    assert!(verifies(&directory, &twice, &certificate));
    // A change of the first signature breaks the second one.
    let tampered = changed(&twice, "<X509SerialNumber>1002", "<X509SerialNumber>1003");
    assert!(!verifies(&directory, &tampered, &certificate));
}

fn openssl(directory: &Path, arguments: &[&str]) {
    let output = Command::new("openssl")
        .current_dir(directory)
        .args(arguments)
        .output()
        .expect("openssl runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A certificate with special characters in its name, and a length that needs
/// padding in Base64. `openssl` has the private key.
#[test]
fn xmlsec_accepts_a_certificate_with_padding_and_special_characters() {
    let directory = directory("padding");
    let mut certificate = Vec::new();
    for length in 1..=3 {
        let subject = format!(
            "/C=RS/O=Фирма, д.о.о. <1>/SN=Шћекић/GN=Ђурђа/serialNumber=PNORS-1\
             /CN=Ђурђа \"Ђ\" Шћекић;{}",
            "x".repeat(length)
        );
        openssl(
            &directory,
            &[
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-noenc",
                "-utf8",
                "-days",
                "30",
                "-outform",
                "DER",
                "-keyout",
                "key.pem",
                "-out",
                "certificate.der",
                "-addext",
                "keyUsage=critical,nonRepudiation",
                "-subj",
                &subject,
            ],
        );
        certificate = fs::read(directory.join("certificate.der")).unwrap();
        if certificate.len() % 3 != 0 {
            break;
        }
    }
    let base64 = STANDARD.encode(&certificate);
    assert!(base64.ends_with('='));

    let bridge = Bridge::start();
    *bridge.cards.certificates.lock().unwrap() = Ok(vec![certificate.clone()]);
    let mut page = bridge.connect();
    let alias = page.choose_certificate();
    page.send(&sign_xml(&alias, "", LOGIN).to_string());
    let (request, reply) = bridge.sign_request();
    assert_eq!(request.holder, "Ђурђа Шћекић");
    fs::write(directory.join("digest"), request.digest).unwrap();
    openssl(
        &directory,
        &[
            "pkeyutl",
            "-sign",
            "-inkey",
            "key.pem",
            "-pkeyopt",
            "digest:sha256",
            "-in",
            "digest",
            "-out",
            "signature",
        ],
    );
    reply.send(Answer::Signed(
        fs::read(directory.join("signature")).unwrap(),
    ));
    let document = signed_document(&page.receive());

    let text = String::from_utf8(document.clone()).unwrap();
    assert!(text.contains(&format!("<X509Certificate>{base64}</X509Certificate>")));
    let subject = "CN=\"Ђурђа \\\"Ђ\\\" Шћекић;";
    assert!(
        text.contains(&format!("<X509SubjectName>{subject}")),
        "{text}"
    );
    assert!(verifies(&directory, &document, &certificate));
}

/// An old certificate stays on some cards.
#[test]
fn an_expired_certificate_is_not_offered() {
    let directory = directory("expired");
    openssl(
        &directory,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-noenc",
            "-not_before",
            "20200101000000Z",
            "-not_after",
            "20200102000000Z",
            "-outform",
            "DER",
            "-keyout",
            "key.pem",
            "-out",
            "certificate.der",
            "-subj",
            "/CN=Old",
        ],
    );
    let bridge = Bridge::start();
    let certificate = fs::read(directory.join("certificate.der")).unwrap();
    *bridge.cards.certificates.lock().unwrap() = Ok(vec![certificate]);
    let mut page = bridge.connect();
    page.ask(&get_info());
    page.ask(&get_terminals());
    assert_eq!(
        page.ask(&get_certificates("")),
        r#"{"operation":"GET_CERTIFICATES","status":0,"payload":{"certificates":[]}}"#
    );
}
