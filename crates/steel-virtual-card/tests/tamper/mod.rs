//! A card whose answers a test can change.

use steel_card::{Channel, End, Error, Transport};
use steel_virtual_card::{Received, VirtualCard};

/// `Some` replaces the answer of the card.
pub type Change<'a> = dyn FnMut(&[u8], &mut VirtualCard) -> Option<Result<Vec<u8>, Error>> + 'a;

pub struct Tamper<'a> {
    pub card: VirtualCard,
    /// Each command that the card code sent, also if the card did not get it.
    pub sent: Vec<Received>,
    /// The error of the next start of a transaction.
    pub begin_error: Option<Error>,
    /// The error of the next end of a transaction, after the operation ran.
    pub end_error: Option<Error>,
    /// The card that is in the reader after the next reset.
    pub after_reset: Option<VirtualCard>,
    change: Box<Change<'a>>,
}

impl<'a> Tamper<'a> {
    pub fn new(
        card: VirtualCard,
        change: impl FnMut(&[u8], &mut VirtualCard) -> Option<Result<Vec<u8>, Error>> + 'a,
    ) -> Self {
        Self {
            card,
            sent: Vec::new(),
            begin_error: None,
            end_error: None,
            after_reset: None,
            change: Box::new(change),
        }
    }
}

impl Channel for Tamper<'_> {
    fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
        self.sent.push(Received(command.to_vec()));
        match (self.change)(command, &mut self.card) {
            Some(answer) => answer,
            None => self.card.transmit(command),
        }
    }

    fn reset(&mut self) -> Result<(), Error> {
        if let Some(card) = self.after_reset.take() {
            self.card = card;
        }
        Channel::reset(&mut self.card)
    }
}

impl Transport for Tamper<'_> {
    fn atr(&mut self) -> Result<Vec<u8>, Error> {
        Transport::atr(&mut self.card)
    }

    fn transaction(
        &mut self,
        end: End,
        operation: &mut dyn FnMut(&mut dyn Channel),
    ) -> Result<(), Error> {
        if let Some(error) = self.begin_error.take() {
            return Err(error);
        }
        operation(self);
        if let Some(error) = self.end_error.take() {
            return Err(error);
        }
        if end == End::Reset {
            self.card.reset();
        }
        Ok(())
    }
}
