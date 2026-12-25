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
        let transaction = match card.transaction2() {
            Ok(transaction) => transaction,
            Err((card, pcsc::Error::ResetCard)) => {
                // Make the next call work, but tell the caller about this one.
                // The caller decides if the user action starts again.
                card.reconnect(ShareMode::Shared, Protocols::ANY, Disposition::LeaveCard)?;
                return Err(Error::CardReset);
            }
            Err((_, error)) => return Err(error.into()),
        };
        operation(&mut PcscChannel(&transaction));
        // The result of the operation is more important than a failure to end
        // the transaction: for example, a PIN change is already done.
        match end {
            End::Leave => drop(transaction.end(Disposition::LeaveCard)),
            End::Reset => {
                let failed = transaction
                    .end(Disposition::ResetCard)
                    .map_err(|(transaction, _)| drop(transaction))
                    .is_err();
                // PC/SC marks this connection as reset too, so connect again. If
                // the transaction could not reset the card, this is the second
                // way to do it. If it also fails, the card is gone.
                let disposition = if failed {
                    Disposition::ResetCard
                } else {
                    Disposition::LeaveCard
                };
                let _ = card.reconnect(ShareMode::Shared, Protocols::ANY, disposition);
            }
        }
        Ok(())
    }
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

struct PcscChannel<'a, 'card>(&'a Transaction<'card>);

impl Channel for PcscChannel<'_, '_> {
    fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
        // The buffer is larger than any response to a short command.
        let mut buffer = Zeroizing::new([0; pcsc::MAX_BUFFER_SIZE]);
        Ok(self.0.transmit(command, buffer.as_mut_slice())?.to_vec())
    }
}
