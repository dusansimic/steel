use crate::Error;

/// What happens to the card when a transaction ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Leave,
    /// Reset the card, so that the next program must ask for the PIN again. A
    /// card that got no command and no reset in the transaction stays as it is:
    /// the login in it is of another program.
    Reset,
}

/// Exclusive access to a card for the time of one transaction.
pub trait Channel {
    /// Sends one command APDU and returns the response with SW1 and SW2.
    /// An implementation sends the command one time and never repeats it.
    fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error>;

    /// Resets the card and keeps the transaction. After that, the card has no
    /// selected application and no checked PIN.
    fn reset(&mut self) -> Result<(), Error>;
}

/// A connection to one card. Drop the value to disconnect.
pub trait Transport {
    fn atr(&mut self) -> Result<Vec<u8>, Error>;

    /// Runs `operation` one time in a transaction and then ends it as `end`
    /// says. An error means one of two things. The transaction did not start
    /// and `operation` did not run. Or `operation` ran, the end was
    /// [`End::Reset`] and the card did not reset: [`Error::ResetFailed`] without a
    /// cause.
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
