use crate::Error;

/// What happens to the card when a transaction ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Leave,
    /// Reset the card, so that the next program must ask for the PIN again.
    Reset,
}

/// Exclusive access to a card for the time of one transaction.
pub trait Channel {
    /// Sends one command APDU and returns the response with SW1 and SW2.
    /// An implementation sends the command one time and never repeats it.
    fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error>;
}

/// A connection to one card. Drop the value to disconnect.
pub trait Transport {
    fn atr(&mut self) -> Result<Vec<u8>, Error>;

    /// Runs `operation` one time in a transaction and then ends it as `end` says.
    /// An error means that the transaction did not start and `operation` did not run.
    fn transaction(
        &mut self,
        end: End,
        operation: &mut dyn FnMut(&mut dyn Channel),
    ) -> Result<(), Error>;
}

impl<T: Transport + ?Sized> Transport for &mut T {
    fn atr(&mut self) -> Result<Vec<u8>, Error> {
        (**self).atr()
    }

    fn transaction(
        &mut self,
        end: End,
        operation: &mut dyn FnMut(&mut dyn Channel),
    ) -> Result<(), Error> {
        (**self).transaction(end, operation)
    }
}
