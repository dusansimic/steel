# Manual check before a release

`release.yml` makes a draft release. Do this list with the files of the draft,
then publish it. Only a person does these tests, with a real card
(`docs/safety.md`, rule 10). Do not put data from the card into an issue, a log
or a screenshot.

**Stop** if the card does not have 3 PIN attempts at the start, or if one action
uses more than one attempt.

## Clean Fedora

Use a new installation, or a new user with no Steel files.

- [ ] `sha256sum --check --ignore-missing SHA256SUMS` is OK.
- [ ] `gh attestation verify steel-x86_64.flatpak --repo dusansimic/steel` is OK.
- [ ] `systemctl is-enabled pcscd.socket` is `enabled`.
- [ ] `flatpak install --user steel-x86_64.flatpak` installs Steel and the
      runtime.
- [ ] The app has its icon and name. About Steel shows the version of the tag.

## Real card

- [ ] Without a card, Steel asks for the card and shows the reader name.
- [ ] All fields and the photo agree with the card.
- [ ] A copy button copies its field.
- [ ] Save PDF and Print show all fields, also in Cyrillic.
- [ ] Serbian (Latin and Cyrillic) shows no English text.
- [ ] Both certificates show their date.

## eUprava

- [ ] "Open" asks for permission and names the two files. "Install and Open"
      opens eUprava, and the status shows "Installed".
- [ ] After a restart of the browser, the login works in Firefox and in
      Chromium while Steel is open. Both browsers come from the Fedora packages.

## ePorezi

SmartBox must not run.

- [ ] Login in Firefox and in Chromium. Leave the PIN field of the page empty.
      Chromium asks for permission to connect to this computer.
- [ ] Steel shows its own PIN dialog, and it names the login.
- [ ] Start `flatpak run me.dusansimic.Steel --test-portal` and sign an OLZ form
      on the test portal. The dialog names the form.
- [ ] A second signature shows a second dialog.

## PIN safety

Start with 3 attempts.

- [ ] Cancel the PIN dialog. The card still has 3 attempts.
- [ ] Type 3 digits, and then letters. "Sign" stays off, and the card still has
      3 attempts.
- [ ] Type a wrong PIN **one time**. The page shows an error, and the card has
      2 attempts.
- [ ] Type the correct PIN. The card has 3 attempts again.
- [ ] After this signature, another program must ask for the PIN: start the
      eUprava login in the browser. It asks for the PIN.

Never use a second wrong PIN on a real card. The warning before the last attempt
is only tested with the virtual card: the scenario `test_e6_last_attempt` in the
`e2e` job of the release must be green.

## Removal

- [ ] Remove the card. All data goes away.
- [ ] Remove the card while the PIN dialog is open. Steel shows a message and
      continues.
- [ ] "Remove Browser Support" in the menu of the row "Browser support"
      deletes `~/.local/share/steel/libsrb-id-pkcs11.so` and
      `~/.config/pkcs11/modules/steel.module`.
- [ ] `flatpak uninstall me.dusansimic.Steel` removes the app.
