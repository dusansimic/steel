use std::ffi::CString;
use std::fmt;

use pcsc::{Card, Context, Disposition, Protocols, Scope, ShareMode, Transaction};
use zeroize::Zeroizing;

use crate::{Channel, End, Error, Transport};

/// A card in a PC/SC reader. The connection is shared with other programs.
pub struct PcscTransport {
    // `None` only during `drop`.
    card: Option<Card>,
}

impl PcscTransport {
    pub fn connect(reader: &str) -> Result<Self, Error> {
        let name = CString::new(reader).map_err(|_| Error::NoReader)?;
        let context = Context::establish(Scope::User)?;
        let card = context.connect(&name, ShareMode::Shared, Protocols::ANY)?;
        Ok(Self { card: Some(card) })
    }

    fn card(&mut self) -> Result<&mut Card, Error> {
        self.card.as_mut().ok_or(Error::CardRemoved)
    }
}

impl fmt::Debug for PcscTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PcscTransport")
    }
}

impl Transport for PcscTransport {
    fn atr(&mut self) -> Result<Vec<u8>, Error> {
        let card = self.card()?;
        let status = match card.status2_owned() {
            // No command goes to the card here, so connect again and continue.
            Err(pcsc::Error::ResetCard) => {
                card.reconnect(ShareMode::Shared, Protocols::ANY, Disposition::LeaveCard)?;
                card.status2_owned()?
            }
            status => status?,
        };
        Ok(status.atr().to_vec())
    }

    fn transaction(
        &mut self,
        end: End,
        operation: &mut dyn FnMut(&mut dyn Channel),
    ) -> Result<(), Error> {
        let card = self.card()?;
        let mut transaction = match card.transaction2() {
            Ok(transaction) => transaction,
            Err((card, pcsc::Error::ResetCard)) => {
                // Make the next call work, but tell the caller about this one.
                // The caller decides if the user action starts again.
                card.reconnect(ShareMode::Shared, Protocols::ANY, Disposition::LeaveCard)?;
                return Err(Error::CardReset);
            }
            Err((_, error)) => return Err(error.into()),
        };
        let mut channel = PcscChannel {
            transaction: &mut transaction,
            used: false,
        };
        operation(&mut channel);
        let end = if channel.used { end } else { End::Leave };
        let reset = match end {
            // The result of the operation is more important than a failure to
            // end the transaction: for example, a PIN change is already done.
            End::Leave => {
                drop(transaction.end(Disposition::LeaveCard));
                return Ok(());
            }
            // pcsc-lite releases the lock also when the reset failed, so the
            // transaction is over in both cases.
            End::Reset => {
                transaction
                    .end(Disposition::ResetCard)
                    .map_err(|(transaction, error)| {
                        drop(transaction);
                        error
                    })
            }
        };
        match reset {
            Ok(()) => {
                // PC/SC marks this connection as reset too, so connect again.
                // A failure shows in the next call.
                let _ = card.reconnect(ShareMode::Shared, Protocols::ANY, Disposition::LeaveCard);
                Ok(())
            }
            Err(error) => self.reset_again(error),
        }
    }
}

impl PcscTransport {
    /// The second try after a failed reset at the end of a transaction. Only two
    /// things show that no login is left: the reader driver reports a
    /// successful reset, or the card is not in the reader. `SCardDisconnect`
    /// reports success also when it failed to remove the power, and a
    /// reconnect with `SCARD_UNPOWER_CARD` ignores that failure too.
    fn reset_again(&mut self, end_error: pcsc::Error) -> Result<(), Error> {
        let reset =
            self.card()?
                .reconnect(ShareMode::Shared, Protocols::ANY, Disposition::ResetCard);
        match reset {
            Ok(()) => Ok(()),
            Err(error) if is_removal(error) || is_removal(end_error) => Ok(()),
            Err(_) => {
                // Only cleanup: its result proves nothing.
                if let Some(card) = self.card.take() {
                    let _ = card.disconnect(Disposition::UnpowerCard);
                }
                Err(Error::ResetFailed(None))
            }
        }
    }
}

fn is_removal(error: pcsc::Error) -> bool {
    matches!(error, pcsc::Error::RemovedCard | pcsc::Error::NoSmartcard)
}

impl Drop for PcscTransport {
    fn drop(&mut self) {
        // The default of the `pcsc` crate resets the card. That ends the login of
        // other programs, so disconnect and leave the card as it is.
        if let Some(card) = self.card.take() {
            let _ = card.disconnect(Disposition::LeaveCard);
        }
    }
}

struct PcscChannel<'a, 'card> {
    transaction: &'a mut Transaction<'card>,
    /// True after the first command or reset.
    used: bool,
}

impl Channel for PcscChannel<'_, '_> {
    fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
        self.used = true;
        // The buffer is larger than any response to a short command.
        let mut buffer = Zeroizing::new([0; pcsc::MAX_BUFFER_SIZE]);
        Ok(self
            .transaction
            .transmit(command, buffer.as_mut_slice())?
            .to_vec())
    }

    fn reset(&mut self) -> Result<(), Error> {
        self.used = true;
        // This also clears the reset mark of this connection.
        self.transaction
            .reconnect(ShareMode::Shared, Protocols::ANY, Disposition::ResetCard)?;
        Ok(())
    }
}
