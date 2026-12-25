"""Many threads in one process use the module, as in a browser.

    threads.py MODULE

First, one thread closes a session while another thread signs with it. To make
the signature wait, the program holds the card with its own PC/SC transaction.

Then one thread opens and closes sessions, so the module moves its session
table. At the same time, other threads sign and list objects.

The program makes one `C_Login` with the PIN from the variable `PIN`. It checks
each signature with the public key and prints the number of signatures.
"""

import contextlib
import ctypes
import faulthandler
import hashlib
import os
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from ctypes import byref, c_char_p, c_long, c_ulong, c_void_p

# Enough sessions that the session table of the module grows two times.
SESSIONS = 14
MINIMUM_SIGNATURES = 5

CKO_CERTIFICATE, CKO_PUBLIC_KEY, CKO_PRIVATE_KEY = 1, 2, 3
CKA_CLASS, CKA_VALUE, CKA_ID = 0x0, 0x11, 0x102
CKA_MODULUS, CKA_PUBLIC_EXPONENT = 0x120, 0x122
CKM_SHA256_RSA_PKCS = 0x40
CKF_SERIAL_SESSION = 4
CKU_USER = 1
# The start of the DigestInfo structure for SHA-256 (RFC 8017).
SHA256_INFO = bytes.fromhex("3031300d060960864801650304020105000420")


class Attribute(ctypes.Structure):
    _fields_ = [("type", c_ulong), ("value", c_void_p), ("length", c_ulong)]


class Mechanism(ctypes.Structure):
    _fields_ = [("type", c_ulong), ("value", c_void_p), ("length", c_ulong)]


module = ctypes.CDLL(sys.argv[1])
pcsc = ctypes.CDLL("libpcsclite.so.1")


def call(name, *arguments):
    function = getattr(module, name)
    function.restype = c_ulong
    return function(*(c_ulong(a) if isinstance(a, int) else a for a in arguments))


def ok(name, *arguments):
    result = call(name, *arguments)
    assert result == 0, f"{name} gives {result:#x}"


def scard(name, *arguments):
    result = getattr(pcsc, name)(*arguments)
    assert result == 0, f"{name} gives {result & 0xFFFFFFFF:#x}"


@contextlib.contextmanager
def card_held():
    """Another program uses the card, so the card commands of the module wait."""
    shared, any_protocol = c_ulong(2), c_ulong(3)
    context, card, protocol = c_long(), c_long(), c_ulong()
    scard("SCardEstablishContext", shared, None, None, byref(context))
    readers = ctypes.create_string_buffer(1024)
    length = c_ulong(len(readers))
    scard("SCardListReaders", context, None, readers, byref(length))
    # Only the reader with the card accepts a connection.
    assert any(
        not pcsc.SCardConnect(
            context, name, shared, any_protocol, byref(card), byref(protocol)
        )
        for name in readers.raw[: length.value].split(b"\0")
        if name
    ), "no card"
    scard("SCardBeginTransaction", card)
    try:
        yield
    finally:
        # The value 0 leaves the card as it is.
        scard("SCardEndTransaction", card, c_ulong(0))
        scard("SCardReleaseContext", context)


def open_session(slot):
    session = c_ulong()
    ok("C_OpenSession", slot, CKF_SERIAL_SESSION, None, None, byref(session))
    return session.value


def objects(session):
    """The handle and the class of each object."""
    ok("C_FindObjectsInit", session, None, 0)
    handles = (c_ulong * 32)()
    count = c_ulong()
    ok("C_FindObjects", session, handles, len(handles), byref(count))
    ok("C_FindObjectsFinal", session)
    return [
        (handle, int.from_bytes(attribute(session, handle, CKA_CLASS), sys.byteorder))
        for handle in handles[: count.value]
    ]


def attribute(session, handle, kind):
    value = ctypes.create_string_buffer(4096)
    template = Attribute(kind, ctypes.cast(value, c_void_p), len(value))
    ok("C_GetAttributeValue", session, handle, byref(template), 1)
    return value.raw[: template.length]


def started(event):
    """Waits until the thread is about to call the module, and then some time
    more: nothing shows from outside that the call is in the module."""
    assert event.wait(10), "a thread does not start"
    time.sleep(1)


def sign(session, key, data, in_signature=None):
    """Gives the first error and the signature. Sets the event directly before
    `C_Sign`."""
    mechanism = Mechanism(CKM_SHA256_RSA_PKCS, None, 0)
    result = call("C_SignInit", session, byref(mechanism), key)
    if result:
        return result, b""
    signature = ctypes.create_string_buffer(512)
    length = c_ulong(len(signature))
    if in_signature:
        in_signature.set()
    result = call(
        "C_Sign", session, c_char_p(data), len(data), signature, byref(length)
    )
    return result, signature.raw[: length.value]


def check_signature(public, data, signature):
    modulus, exponent = public
    size = (modulus.bit_length() + 7) // 8
    info = SHA256_INFO + hashlib.sha256(data).digest()
    expected = b"\x00\x01" + b"\xff" * (size - 3 - len(info)) + b"\x00" + info
    value = pow(int.from_bytes(signature), exponent, modulus)
    assert len(signature) == size, "a signature with a wrong length"
    assert value == int.from_bytes(expected), "a wrong signature"


def close_during_a_signature(slot, key, public):
    """The module must close the session only after the signature."""
    session = open_session(slot)
    data = b"data of a session that closes during the signature"
    in_signature, in_close = threading.Event(), threading.Event()

    def close():
        in_close.set()
        return call("C_CloseSession", session)

    # The card is free again before the pool waits for its threads.
    with ThreadPoolExecutor() as pool, card_held():
        signing = pool.submit(sign, session, key, data, in_signature)
        started(in_signature)
        assert not signing.done(), "the signature does not wait for the card"
        closing = pool.submit(close)
        started(in_close)
    result, signature = signing.result()
    assert result == 0, f"the signature gives {result:#x}"
    check_signature(public, data, signature)
    assert closing.result() == 0, f"the close gives {closing.result():#x}"


def main():
    # A crash in the module leaves a trace in the log.
    faulthandler.enable()
    ok("C_Initialize", None)
    slots = (c_ulong * 8)()
    count = c_ulong(len(slots))
    ok("C_GetSlotList", ctypes.c_ubyte(1), slots, byref(count))
    assert count.value == 1, "not exactly one card"
    slot = slots[0]

    signer, lister = open_session(slot), open_session(slot)
    pin = os.environ["PIN"].encode()
    ok("C_Login", signer, CKU_USER, c_char_p(pin), len(pin))

    listing = objects(lister)
    key = next(handle for handle, kind in listing if kind == CKO_PRIVATE_KEY)
    identifier = attribute(signer, key, CKA_ID)
    public = next(
        handle
        for handle, kind in listing
        if kind == CKO_PUBLIC_KEY and attribute(lister, handle, CKA_ID) == identifier
    )
    public = tuple(
        int.from_bytes(attribute(lister, public, kind))
        for kind in (CKA_MODULUS, CKA_PUBLIC_EXPONENT)
    )
    certificates = [
        (handle, attribute(lister, handle, CKA_VALUE))
        for handle, kind in listing
        if kind == CKO_CERTIFICATE
    ]

    close_during_a_signature(slot, key, public)

    done = threading.Event()
    signatures = [None]  # The signature above.

    def open_and_close():
        opened = []
        for _ in range(SESSIONS):
            if done.is_set():
                break
            opened.append(open_session(slot))
        for session in opened:
            ok("C_CloseSession", session)

    def sign_again():
        number = 0
        while not done.is_set() or number < MINIMUM_SIGNATURES:
            data = f"data number {number}".encode()
            result, signature = sign(signer, key, data)
            assert result == 0, f"the signature gives {result:#x}"
            check_signature(public, data, signature)
            signatures.append(number)
            number += 1

    def list_again():
        info = ctypes.create_string_buffer(512)
        number = c_ulong()
        while not done.is_set():
            # These two calls read the readers again.
            ok("C_GetSlotList", ctypes.c_ubyte(1), None, byref(number))
            ok("C_GetTokenInfo", slot, info)
            assert objects(lister) == listing, "another list of objects"
            for handle, value in certificates:
                assert attribute(lister, handle, CKA_VALUE) == value, (
                    "another certificate"
                )

    def until_done(work):
        try:
            work()
        finally:
            # One thread ends, because it is ready or because it fails.
            done.set()

    with ThreadPoolExecutor() as pool:
        running = [
            pool.submit(until_done, work)
            for work in (open_and_close, sign_again, list_again)
        ]
    for thread in running:
        thread.result()
    ok("C_Finalize", None)
    print(f"signatures: {len(signatures)}")


main()
