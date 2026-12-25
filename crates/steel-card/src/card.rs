use zeroize::Zeroizing;

use crate::apdu::{Command, FILE_NOT_FOUND, OK, Session};
use crate::certificate::RsaKey;
use crate::pin::pkcs1_sha256_block;
use crate::{
    Address, Certificate, Certificates, Document, DocumentKind, End, Error, Identity, KeyId,
    LastAttempt, Person, Pin, Role, Transport, certificate, key_map,
};

/// The card application with the keys and certificates (PKCS#15).
const CRYPTO_AID: &[u8] = b"\xA0\x00\x00\x00\x63PKCS-15";

const DOCUMENT_FILE: [u8; 2] = [0x0F, 0x02];
const PERSON_FILE: [u8; 2] = [0x0F, 0x03];
const ADDRESS_FILE: [u8; 2] = [0x0F, 0x04];
const PHOTO_FILE: [u8; 2] = [0x0F, 0x06];

/// An inserted card. Each method is one PC/SC transaction and selects the card
/// application that it needs, because other programs use the card too.
///
/// Connect for each user action and then drop the value. A connection that
/// stays open gets [`Error::CardReset`] after another program reset the card.
#[derive(Debug)]
pub struct Card<T> {
    transport: T,
}

impl<T: Transport> Card<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Reads all text data. Needs no PIN.
    pub fn read_identity(&mut self) -> Result<Identity, Error> {
        let atr = self.transport.atr()?;
        self.transaction(End::Leave, |session| {
            let kind = select_document(session, atr)?;
            Ok(Identity {
                kind,
                document: Document::parse(&read_data_file(session, DOCUMENT_FILE)?)?,
                person: Person::parse(&read_data_file(session, PERSON_FILE)?)?,
                address: Address::parse(&read_data_file(session, ADDRESS_FILE)?)?,
            })
        })
    }

    /// Reads the photo as a JPEG image. This is the slowest read, so it is
    /// separate from [`Card::read_identity`].
    pub fn read_photo(&mut self) -> Result<Vec<u8>, Error> {
        let atr = self.transport.atr()?;
        self.transaction(End::Leave, |session| {
            select_document(session, atr)?;
            let mut content = read_data_file(session, PHOTO_FILE)?;
            // Four more bytes come before the image.
            if !content
                .get(4..)
                .is_some_and(|jpeg| jpeg.starts_with(&[0xFF, 0xD8]))
            {
                return Err(Error::Malformed("the photo is not a JPEG image"));
            }
            content.drain(..4);
            Ok(content)
        })
    }

    /// Reads the certificates. Needs no PIN. A card without certificates gives
    /// an empty list.
    pub fn certificates(&mut self) -> Result<Certificates, Error> {
        self.transaction(End::Leave, |session| {
            match session.select_application(CRYPTO_AID)? {
                OK => {}
                FILE_NOT_FOUND => return Ok(Certificates::default()),
                status => {
                    return Err(Error::Status {
                        command: "select crypto application",
                        status,
                    });
                }
            }
            let mut found = Certificates::default();
            let mut public_keys = Vec::new();
            for file in certificate::FILES {
                match read_certificate(session, file) {
                    Ok(None) => {}
                    Ok(Some((certificate, public_key))) => {
                        found.list.push(certificate);
                        public_keys.push(public_key);
                    }
                    // One damaged file must not hide the other certificate.
                    Err(Error::Malformed(_) | Error::Status { .. }) => found.damaged = true,
                    Err(error) => return Err(error),
                }
            }
            if found.list.is_empty() {
                return Ok(found);
            }
            match key_map::private_keys(session) {
                Ok(keys) => {
                    for (certificate, public_key) in found.list.iter_mut().zip(public_keys) {
                        certificate.key = keys
                            .iter()
                            .find(|(_, key)| public_key.as_ref() == Some(key))
                            .map(|&(id, _)| id);
                    }
                }
                // A damaged key map must not hide the certificates.
                Err(Error::Malformed(_) | Error::Status { .. }) => {}
                Err(error) => return Err(error),
            }
            Ok(found)
        })
    }

    /// The number of PIN attempts that are left. 0 means that the card is locked.
    /// Uses no attempt. It does not end the login of another program, so it
    /// gives [`Error::AlreadyVerified`] during such a login.
    pub fn attempts_left(&mut self) -> Result<u8, Error> {
        self.transaction(End::Leave, |session| {
            select_crypto(session)?;
            attempts_left(session)
        })
    }

    /// Checks the PIN and then resets the card.
    pub fn verify_pin(&mut self, pin: &Pin, last: LastAttempt) -> Result<(), Error> {
        self.transaction(End::Reset, |session| verify(session, None, pin, last))
    }

    /// Changes the PIN and then resets the card. `certificate` (DER) is one of
    /// the card that the user saw: another card gets [`Error::AnotherCard`] and
    /// no PIN. [`Error::ChangeUnknown`] means that the card has the old PIN or
    /// the new one. Each other error, also as the cause of
    /// [`Error::ResetFailed`], means that the PIN did not change.
    pub fn change_pin(
        &mut self,
        certificate: &[u8],
        old: &Pin,
        new: &Pin,
        last: LastAttempt,
    ) -> Result<(), Error> {
        self.transaction(End::Reset, |session| {
            // The card refuses a change without a check of the old PIN before it.
            verify(session, Some(certificate), old, last)?;
            let mut data = Zeroizing::new([0; 16]);
            data[..8].copy_from_slice(old.padded());
            data[8..].copy_from_slice(new.padded());
            change_result(session.change_pin(&data))
        })
    }

    /// Signs a SHA-256 digest with RSA PKCS#1 v1.5. Checks the PIN, signs and
    /// resets the card, also when a step fails. `certificate` (DER) is the one
    /// that the user saw, and `key` is its key: a card without the certificate
    /// gets [`Error::AnotherCard`] and no PIN.
    pub fn sign_sha256(
        &mut self,
        certificate: &[u8],
        key: KeyId,
        digest: &[u8; 32],
        pin: &Pin,
        last: LastAttempt,
    ) -> Result<Vec<u8>, Error> {
        let block = pkcs1_sha256_block(digest);
        self.transaction(End::Reset, |session| {
            verify(session, Some(certificate), pin, last)?;
            // Do not select an application from here: it can cancel the PIN check.
            let [k0, k1] = key.0;
            let set_key = session.exchange(Command {
                header: [0x00, 0x22, 0x41, 0xB6],
                data: &[0x80, 0x01, 0x00, 0x84, 0x02, k0, k1],
                le: None,
            })?;
            if set_key.status != OK {
                return Err(Error::Status {
                    command: "set signature key",
                    status: set_key.status,
                });
            }
            // The first byte of the block goes in P2, the rest is the data.
            let signature = session.exchange(Command {
                header: [0x00, 0x2A, 0x9E, block[0]],
                data: &block[1..],
                le: Some(0),
            })?;
            if signature.status != OK {
                return Err(Error::Status {
                    command: "sign",
                    status: signature.status,
                });
            }
            if signature.data.len() != block.len() {
                return Err(Error::Malformed("signature with a wrong length"));
            }
            Ok(signature.data)
        })
    }

    fn transaction<R>(
        &mut self,
        end: End,
        operation: impl FnOnce(&mut Session<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut operation = Some(operation);
        let mut result = None;
        let ended = self.transport.transaction(end, &mut |channel| {
            if let Some(operation) = operation.take() {
                result = Some(operation(&mut Session::new(channel)));
            }
        });
        match (ended, result) {
            // The caller must know both: the card can still be logged in, and
            // why the operation failed.
            (Err(Error::ResetFailed(_)), Some(Err(cause))) => {
                Err(Error::ResetFailed(Some(Box::new(cause))))
            }
            (Err(error), _) => Err(error),
            (Ok(()), result) => result.expect("a successful transaction runs its operation"),
        }
    }
}

fn select_document(session: &mut Session<'_>, atr: Vec<u8>) -> Result<DocumentKind, Error> {
    // The ATR does not tell the document type, so try each application.
    for kind in DocumentKind::ALL {
        if session.select_application(kind.aid())? == OK {
            return Ok(kind);
        }
    }
    Err(Error::NotRecognised { atr })
}

fn select_crypto(session: &mut Session<'_>) -> Result<(), Error> {
    match session.select_application(CRYPTO_AID)? {
        OK => Ok(()),
        status => Err(Error::Status {
            command: "select crypto application",
            status,
        }),
    }
}

/// A data file has a 4 byte header with the content length at offset 2.
fn read_data_file(session: &mut Session<'_>, file: [u8; 2]) -> Result<Vec<u8>, Error> {
    let status = session.select_path(file)?.status;
    if status != OK {
        return Err(Error::Status {
            command: "select data file",
            status,
        });
    }
    let header = session.read(0, 4)?;
    let length = u16::from_le_bytes([header[2], header[3]]);
    session.read(header.len(), length.into())
}

fn read_certificate(
    session: &mut Session<'_>,
    file: [u8; 2],
) -> Result<Option<(Certificate, Option<RsaKey>)>, Error> {
    read_certificate_der(session, file)?
        .map(Certificate::parse)
        .transpose()
}

/// A certificate file starts with the length of the rest.
fn read_certificate_der(
    session: &mut Session<'_>,
    file: [u8; 2],
) -> Result<Option<Vec<u8>>, Error> {
    match session.select_file(file, None)?.status {
        OK => {}
        FILE_NOT_FOUND => return Ok(None),
        status => {
            return Err(Error::Status {
                command: "select certificate file",
                status,
            });
        }
    }
    let length = session.read(0, 2)?;
    let length = u16::from_le_bytes([length[0], length[1]]);
    if length == 0 {
        return Ok(None);
    }
    let content = session.read(2, length.into())?;
    certificate::decompress(&content).map(Some)
}

/// Stops when the card does not have `certificate`. A card that replaced the
/// one of the user must not get the PIN, and only this connection knows which
/// card gets it.
fn expect_certificate(session: &mut Session<'_>, certificate: &[u8]) -> Result<(), Error> {
    // The usual file of a certificate of this kind comes first, so that the
    // check reads one file.
    let mut files = certificate::FILES;
    if Certificate::parse(certificate.to_vec()).is_ok_and(|(c, _)| c.role == Role::Signature) {
        files.reverse();
    }
    for file in files {
        match read_certificate_der(session, file) {
            Ok(Some(found)) if found == certificate => return Ok(()),
            Ok(_) | Err(Error::Malformed(_) | Error::Status { .. }) => {}
            Err(error) => return Err(error),
        }
    }
    Err(Error::AnotherCard)
}

fn attempts_left(session: &mut Session<'_>) -> Result<u8, Error> {
    match session.pin_state()? {
        OK => Err(Error::AlreadyVerified),
        0x6983 => Ok(0),
        status @ 0x63C0..=0x63C3 => Ok(status.to_be_bytes()[1] & 0x0F),
        status => Err(Error::Status {
            command: "PIN state",
            status,
        }),
    }
}

/// Reads the counter in the same transaction, so it is current, checks that the
/// card has `certificate` and then sends the PIN one time.
fn verify(
    session: &mut Session<'_>,
    certificate: Option<&[u8]>,
    pin: &Pin,
    last: LastAttempt,
) -> Result<(), Error> {
    select_crypto(session)?;
    let attempts = match attempts_left(session) {
        // The login of another program hides the counter. A reset ends it.
        Err(Error::AlreadyVerified) => {
            session.reset()?;
            select_crypto(session)?;
            attempts_left(session)?
        }
        attempts => attempts?,
    };
    // After the reset above: it connects again, maybe to another card.
    if let Some(certificate) = certificate {
        expect_certificate(session, certificate)?;
    }
    match attempts {
        0 => return Err(Error::Locked),
        1 if last == LastAttempt::Refuse => return Err(Error::LastAttempt),
        _ => {}
    }
    pin_result(session.verify_pin(pin.padded())?, "verify PIN")
}

/// The change command went to the card, so a lost or unclear answer does not
/// tell if the PIN changed.
fn change_result(answer: Result<u16, Error>) -> Result<(), Error> {
    let status = answer.map_err(|error| Error::ChangeUnknown(Box::new(error)))?;
    // With these values of SW1 the card did nothing (ISO 7816-4, 5.6).
    let refused = matches!(status.to_be_bytes()[0], 0x64 | 0x67..=0x6E);
    match pin_result(status, "change PIN") {
        Err(error @ Error::Status { .. }) if !refused => Err(Error::ChangeUnknown(Box::new(error))),
        result => result,
    }
}

fn pin_result(status: u16, command: &'static str) -> Result<(), Error> {
    match status {
        OK => Ok(()),
        0x6983 | 0x63C0 => Err(Error::Locked),
        0x63C1..=0x63C3 => Err(Error::WrongPin {
            attempts_left: status.to_be_bytes()[1] & 0x0F,
        }),
        status => Err(Error::Status { command, status }),
    }
}
