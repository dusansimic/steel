//! The commands of the PKCS#11 module srb-id-pkcs11 (Unlicense), in its byte
//! forms: each `SELECT` asks for up to 255 bytes, and the module selects the
//! card application again when it asks for the token.

mod common;

use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::hazmat::PrehashVerifier;
use sha2::Sha256;
use steel_card::{Card, DocumentKind};
use steel_virtual_card::{Received, Scenario, VirtualCard};
use x509_parser::prelude::{FromDer, X509Certificate};

use common::bytes;

const SELECT_APPLICATION: &str = "00 A4 04 00 0C A0 00 00 00 63 50 4B 43 53 2D 31 35 FF";
const VERIFY: &str = "00 20 00 80 08 31 32 33 34 00 00 00 00";
/// The `DigestInfo` header of SHA-256.
const SHA256_PREFIX: &str = "30 31 30 0D 06 09 60 86 48 01 65 03 04 02 01 05 00 04 20";

struct Module(VirtualCard);

impl Module {
    fn send(&mut self, command: &[u8]) -> (Vec<u8>, u16) {
        let mut answer = self.0.process(command).unwrap();
        let status = answer.split_off(answer.len() - 2);
        (answer, u16::from_be_bytes([status[0], status[1]]))
    }

    /// The data of a command that must succeed.
    fn ok(&mut self, command: &str) -> Vec<u8> {
        let (data, status) = self.send(&bytes(command));
        // `Debug` of the record shows only the header.
        assert_eq!(status, 0x9000, "{:?}", Received(bytes(command)));
        data
    }

    /// The size in the answer to the selection of a file.
    fn size(&mut self, file: [u8; 2]) -> usize {
        let (data, status) = self.send(&[0x00, 0xA4, 0x00, 0x00, 0x02, file[0], file[1], 0xFF]);
        assert_eq!(status, 0x9000, "{file:02X?}");
        // The module takes a shorter answer as "no size".
        assert!(data.len() >= 6, "{file:02X?}");
        usize::from(u16::from_be_bytes([data[2], data[3]]))
    }

    fn read_file(&mut self, file: [u8; 2]) -> Vec<u8> {
        let size = self.size(file);
        let mut content = Vec::new();
        while content.len() < size {
            let [.., high, low] = content.len().to_be_bytes();
            let wanted = u8::try_from((size - content.len()).min(0xFF)).unwrap();
            let (data, status) = self.send(&[0x00, 0xB0, high, low, wanted]);
            assert_eq!(status, 0x9000, "{file:02X?}");
            content.extend(data);
        }
        content
    }

    /// The token information, on each request for the slot or the token.
    fn token_info(&mut self) -> Vec<u8> {
        self.ok(SELECT_APPLICATION);
        let size = self.size([0x70, 0xF3]);
        let size = u8::try_from(size).unwrap();
        self.send(&[0x00, 0xB0, 0x00, 0x00, size]).0
    }
}

fn module(scenario: Scenario) -> Module {
    Module(VirtualCard::new(DocumentKind::IdentityCard, scenario))
}

#[test]
fn token_information() {
    let info = module(Scenario::Normal).token_info();
    assert_eq!(info.len(), 48);
    assert!(info.starts_with(b"Steel virtual card "));
}

#[test]
fn object_list() {
    let mut module = module(Scenario::Normal);
    module.ok(SELECT_APPLICATION);
    let index = module.read_file([0x8F, 0xFF]);
    let count = u16::from_le_bytes([index[0], index[1]]);
    let mut private_keys = 0;
    for entry in index[2..].chunks(2).take(count.into()) {
        let object = module.read_file([entry[1], entry[0]]);
        let file = [object[1], object[2]];
        match object[0] {
            1 => {
                // Zlib from offset 6, and a name header of 3 bytes: `30 81`.
                let certificate = module.read_file(file);
                assert_eq!(certificate[6], 0x78);
            }
            2 => {
                let public_key = module.read_file(file);
                assert_eq!(public_key[..2], [0x00, 0x05]);
                let private_key = [public_key[3], public_key[4]];
                assert_eq!(module.size(private_key), 256);
                private_keys += 1;
                // The card never gives the content of a private key.
                let (data, status) = module.send(&[0x00, 0xB0, 0x00, 0x00, 0xFF]);
                assert_eq!((data.len(), status), (0, 0x6982));
            }
            class => assert_eq!(class, 3),
        }
    }
    assert_eq!(private_keys, 2);
}

#[test]
fn names_have_a_header_of_three_bytes() {
    let mut card = VirtualCard::new(DocumentKind::IdentityCard, Scenario::Normal);
    for certificate in Card::new(&mut card).certificates().unwrap().list {
        let (_, parsed) = X509Certificate::from_der(&certificate.der).unwrap();
        for name in [parsed.subject().as_raw(), parsed.issuer().as_raw()] {
            assert_eq!(name[..2], [0x30, 0x81]);
        }
    }
}

#[test]
fn signatures() {
    let digest = [0x5A; 32];
    let digest_info = [bytes(SHA256_PREFIX), digest.to_vec()].concat();
    let mut card = VirtualCard::new(DocumentKind::IdentityCard, Scenario::Normal);
    let certificate = Card::new(&mut card).certificates().unwrap().list.remove(1);
    let (_, parsed) = X509Certificate::from_der(&certificate.der).unwrap();
    let key = rsa::PublicKey::from_public_key_der(parsed.public_key().raw).unwrap();
    let key = VerifyingKey::<Sha256>::new(key);
    let mut module = Module(card);
    module.ok(SELECT_APPLICATION);
    module.ok(VERIFY);

    // The card pads: `CKM_SHA256_RSA_PKCS`.
    module.ok("00 22 41 B6 07 80 01 02 84 02 60 19");
    let length = u8::try_from(digest_info.len()).unwrap();
    let command = [&[0x00, 0x2A, 0x9E, 0x00, length][..], &digest_info, &[0]].concat();
    let (padded_by_card, status) = module.send(&command);
    assert_eq!(status, 0x9000);

    // The module pads: `CKM_RSA_PKCS`, as for a TLS login.
    module.ok("00 22 41 B6 07 80 01 00 84 02 60 19");
    let padding = vec![0xFF; 256 - 3 - digest_info.len()];
    let block = [&[0, 1][..], &padding, &[0], &digest_info].concat();
    let command = [
        &[0x00, 0x2A, 0x9E, block[0], 0xFF][..],
        &block[1..],
        &[0x00],
    ]
    .concat();
    let (padded_by_module, status) = module.send(&command);
    assert_eq!(status, 0x9000);

    assert_eq!(padded_by_card, padded_by_module);
    let signature = Signature::try_from(padded_by_card.as_slice()).unwrap();
    key.verify_prehash(&digest, &signature).unwrap();
}

#[test]
fn a_login_survives_a_request_for_the_token() {
    for (scenario, survives) in [
        (Scenario::Normal, false),
        (Scenario::LoginSurvivesSelection, true),
    ] {
        let mut module = module(scenario);
        module.ok(SELECT_APPLICATION);
        module.ok(VERIFY);
        module.token_info();
        assert_eq!(module.0.is_verified(), survives, "{scenario:?}");
    }
}

#[test]
fn pin_change() {
    let mut module = module(Scenario::Normal);
    module.ok(SELECT_APPLICATION);
    module.ok(VERIFY);
    module.ok("00 24 00 80 10 31 32 33 34 00 00 00 00 38 37 36 35 34 33 32 31");
    module.ok("00 20 00 80 08 38 37 36 35 34 33 32 31");
}

#[test]
fn random_numbers() {
    let mut module = module(Scenario::Normal);
    let first = module.ok("B0 83 00 00 20");
    assert_eq!(first.len(), 32);
    assert_ne!(first, module.ok("B0 83 00 00 20"));
}
