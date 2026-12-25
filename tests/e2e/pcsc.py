"""Exclusive access to a card, as another program asks for it."""

import contextlib
import ctypes

SCOPE_SYSTEM = 2
SHARE_EXCLUSIVE = 1
SHARE_SHARED = 2
PROTOCOL_ANY = 3
LEAVE_CARD = 0
SUCCESS = 0
SHARING_VIOLATION = 0x8010000B

_library = ctypes.CDLL("libpcsclite.so.1")
# pcsc-lite: LONG and SCARDHANDLE are `long`, DWORD is `unsigned long`.
for _name in (
    "SCardEstablishContext",
    "SCardConnect",
    "SCardDisconnect",
    "SCardReleaseContext",
):
    getattr(_library, _name).restype = ctypes.c_long


@contextlib.contextmanager
def connection(reader, share):
    """Gives the result code of a connection to the card in `reader`."""
    context = ctypes.c_long()
    result = _library.SCardEstablishContext(
        ctypes.c_ulong(SCOPE_SYSTEM), None, None, ctypes.byref(context)
    )
    assert result == SUCCESS, "no smart card service"
    card = ctypes.c_long()
    protocol = ctypes.c_ulong()
    result = _library.SCardConnect(
        context,
        reader.encode(),
        ctypes.c_ulong(share),
        ctypes.c_ulong(PROTOCOL_ANY),
        ctypes.byref(card),
        ctypes.byref(protocol),
    )
    try:
        yield result & 0xFFFFFFFF
    finally:
        if result == SUCCESS:
            _library.SCardDisconnect(card, ctypes.c_ulong(LEAVE_CARD))
        _library.SCardReleaseContext(context)
