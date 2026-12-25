use std::fmt::Write as _;

/// All errors of the crate. No variant contains personal data.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the smart card service does not run")]
    ServiceUnavailable,
    #[error("no card reader")]
    NoReader,
    #[error("no card in the reader")]
    NoCard,
    #[error("the card was removed")]
    CardRemoved,
    /// The card does not have the certificate that the user saw. It got no PIN.
    #[error("another card is in the reader")]
    AnotherCard,
    #[error("another program reset the card")]
    CardReset,
    #[error("the card is not recognised (ATR {})", hex(.atr))]
    NotRecognised { atr: Vec<u8> },
    #[error("a PIN has 4 to 8 digits")]
    PinFormat,
    #[error("wrong PIN, attempts left: {attempts_left}")]
    WrongPin { attempts_left: u8 },
    #[error("the PIN is locked")]
    Locked,
    #[error("one PIN attempt is left and the user did not confirm it")]
    LastAttempt,
    /// The card does not tell the number of attempts while a PIN check of
    /// another program is active.
    #[error("another program is logged in to the card")]
    AlreadyVerified,
    /// The command that changes the PIN went to the card, but no clear answer
    /// came back. The card has the old PIN or the new one. The value is the
    /// cause.
    #[error("it is not known if the PIN changed")]
    ChangeUnknown(#[source] Box<Error>),
    /// The card did not reset at the end of an operation, so it can still accept
    /// a signature without the PIN. `None` means that the operation itself was
    /// successful, for example the PIN is changed. Else the value is the error
    /// of the operation, for example [`Error::WrongPin`].
    #[error("the card did not reset, remove it from the reader")]
    ResetFailed(#[source] Option<Box<Error>>),
    #[error("malformed data on the card: {0}")]
    Malformed(&'static str),
    #[error("the card answered {status:04X} to {command}")]
    Status { command: &'static str, status: u16 },
    #[error("smart card error: {0}")]
    Pcsc(pcsc::Error),
}

impl From<pcsc::Error> for Error {
    fn from(error: pcsc::Error) -> Self {
        use pcsc::Error as Pcsc;
        match error {
            Pcsc::NoService | Pcsc::ServiceStopped => Self::ServiceUnavailable,
            Pcsc::NoReadersAvailable | Pcsc::UnknownReader => Self::NoReader,
            Pcsc::NoSmartcard => Self::NoCard,
            Pcsc::RemovedCard | Pcsc::ReaderUnavailable => Self::CardRemoved,
            Pcsc::ResetCard => Self::CardReset,
            // A card that does not answer, for example one inserted the wrong way.
            Pcsc::UnresponsiveCard => Self::NotRecognised { atr: Vec::new() },
            other => Self::Pcsc(other),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02X}");
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_recognised_shows_the_atr() {
        let error = Error::NotRecognised {
            atr: vec![0x3B, 0x0F],
        };
        assert_eq!(error.to_string(), "the card is not recognised (ATR 3B0F)");
    }
}
