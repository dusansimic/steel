# Safety rules

The card locks after three wrong PINs, and only the police can unlock it. These
rules are mandatory for all code, all tests and all contributors.

1. Never send a PIN to the card two times for one user action. Never retry
   automatically. A PIN change is one `VERIFY` and then at most one change
   command. The card wants the current PIN in both.
2. Check the PIN format (4 to 8 digits) before the card sees it. A bad format
   must not use an attempt.
3. Before each PIN dialog, read the number of remaining attempts. With one
   attempt left, the user must confirm a warning first.
4. Never write the PIN, the JMBG, names or complete card commands (APDU) to a
   log. Keep the PIN in a `Zeroizing` buffer.
5. Drop the `pin` field from ePorezi messages when you parse them. Steel must
   not store it, use it or log it.
6. The bridge listens only on `127.0.0.1` and `::1`. It accepts only
   `Origin: https://eporezi.purs.gov.rs`. No Origin header means refuse. The
   test portal (`https://test.purs.gov.rs`) is permitted only when the app
   starts with `--test-portal`.
7. Each signature needs its own PIN dialog. After a signature or a PIN change,
   reset the card, so the next program must ask for the PIN again.
8. Steel makes no connection to the internet. `cargo deny` blocks HTTP client
   crates.
9. Do not poll the card. Read it one time when it is inserted, and then release
   it. If Steel holds the card, the browser login fails.
10. Automatic tests use only the virtual card. Only a person does tests with a
    real card.
11. When the answer to a PIN change is lost, the card can have the old or the
    new PIN. Say this to the user. Never say that the PIN did not change then.

Test persons are always fictional. No data from a real card goes into the
repository, a log or an artifact.
