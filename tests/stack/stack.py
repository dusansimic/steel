"""The login path of a browser, without the browser.

pcscd, the virtual reader and the virtual card are below. The PKCS#11 module,
p11-kit and NSS are above, as in Firefox and Chromium on Fedora.
`build-aux/test-stack.sh` builds the programs and sets the environment.

pcscd runs as root. The programs that use the card run as a normal user,
because p11-kit ignores the module files of the user root.
"""

import json
import os
import re
import shutil
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import termios
import time
from pathlib import Path

VCARD = os.environ["STEEL_VCARD_BIN"]
MODULE = Path(os.environ["STEEL_MODULE"])
OUTPUT = Path(os.environ["STEEL_STACK_OUTPUT"])

# Any user that is not root. The container needs no account for it.
USER = 12345
PIN = "1234"
WRONG_PIN = "864209"
TOKEN = "Steel virtual card"
PROXY = "/usr/lib64/p11-kit-proxy.so"
TSTCLNT = "/usr/lib64/nss/unsupported-tools/tstclnt"
# Seconds for one program.
LIMIT = 30
# The PIN commands of all steps, in their order.
ALL_PIN_COMMANDS = [
    ("9000", "correct"),  # pkcs11-tool
    ("9000", "correct"),  # threads
    ("9000", "correct"),  # TLS
    ("63C2", "wrong"),  # wrong PIN in pkcs11-tool
    ("63C1", "wrong"),  # wrong PIN in NSS
]


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def wait_until(condition, message):
    deadline = time.monotonic() + LIMIT
    while not (result := condition()):
        check(time.monotonic() < deadline, message)
        time.sleep(0.2)
    return result


class Processes:
    """The programs that run in the background."""

    def __init__(self):
        self.running = []

    def start(self, name, command, **options):
        """Both outputs of the program go to its log, if not set otherwise."""
        log = OUTPUT / f"{name}.log"
        with log.open("wb") as file:
            options.setdefault("stdout", file)
            process = subprocess.Popen(command, stderr=file, **options)
        self.running.append(process)
        return process, log

    def stop(self):
        for process in reversed(self.running):
            process.terminate()
        for process in self.running:
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


class Commands:
    """The list of the commands that the card received."""

    def __init__(self, path):
        self.path = path
        self.seen = 0

    def all(self):
        return [json.loads(line) for line in self.path.read_text().splitlines()]

    def new(self):
        """The commands since the last call."""
        commands = self.all()
        new, self.seen = commands[self.seen :], len(commands)
        return new


def pin_commands(commands):
    """The status and the result of each command that contains a PIN."""
    return [(c["status"], c["pin"]) for c in commands if "pin" in c]


def signatures(commands):
    return [c["status"] for c in commands if c["header"].startswith("002A9E")]


class User:
    """Runs programs as the user of the browser."""

    def __init__(self, home):
        self.home = home
        self.environment = {
            "HOME": str(home),
            "PATH": os.environ["PATH"],
            "LC_ALL": "C.UTF-8",
            "PIN": PIN,
            "WRONG_PIN": WRONG_PIN,
        }

    def run(self, step, *command, fails=False):
        """Gives the output. The command line must not contain a PIN."""
        result = subprocess.run(
            command,
            user=USER,
            group=USER,
            extra_groups=[],
            env=self.environment,
            cwd=self.home,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            timeout=LIMIT,
            check=False,
        )
        log = OUTPUT / f"{step}.log"
        with log.open("ab") as file:
            file.write(f"$ {' '.join(map(str, command))}\n".encode())
            file.write(result.stdout)
        check(
            (result.returncode != 0) == fails,
            f"wrong exit status {result.returncode}, see {log}",
        )
        return result.stdout.decode(errors="replace")


class Terminal:
    """A program on a terminal, where the test types as a user does. NSS asks
    for the PIN there, as a browser does in its dialog."""

    def __init__(self, processes, user, step, *command):
        self.log = OUTPUT / f"{step}.log"
        self.output = b""
        self.terminal, program = os.openpty()
        os.set_blocking(self.terminal, False)
        self.process = subprocess.Popen(
            ["setsid", "--ctty", *command],
            user=USER,
            group=USER,
            extra_groups=[],
            env=user.environment,
            cwd=user.home,
            stdin=program,
            stdout=program,
            stderr=program,
        )
        os.close(program)
        processes.running.append(self.process)

    def read(self):
        try:
            while data := os.read(self.terminal, 65536):
                self.output += data
        except OSError:
            # No data now, or the program closed the terminal.
            pass
        self.log.write_bytes(self.output)

    def prompts(self):
        self.read()
        return self.output.count(b"Enter Password or Pin")

    def enter(self, number, text):
        """Answers the request for the PIN with this number."""
        # NSS stops the echo before it reads the answer.
        wait_until(
            lambda: (
                self.prompts() == number
                and not termios.tcgetattr(self.terminal)[3] & termios.ECHO
            ),
            f"no request number {number} for the PIN, see {self.log}",
        )
        os.write(self.terminal, f"{text}\n".encode())

    def wait_for_prompt(self, number):
        wait_until(
            lambda: self.prompts() == number,
            f"no request number {number} for the PIN, see {self.log}",
        )

    def finish(self):
        """Gives the output after the program ended without an error."""
        wait_until(
            lambda: (self.read(), self.process.poll())[1] is not None,
            f"the program does not end, see {self.log}",
        )
        self.read()
        check(self.process.returncode == 0, f"wrong exit status, see {self.log}")
        return self.output.decode(errors="replace").replace("\r\n", "\n")

    def close(self):
        self.process.kill()
        self.process.wait()
        self.read()


def openssl(*arguments):
    return subprocess.run(
        ["openssl", *arguments], check=True, capture_output=True, timeout=LIMIT
    ).stdout


class Server:
    """`openssl s_server` for one TLS 1.2 connection."""

    def __init__(self, processes, name, directory, *arguments):
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            self.port = str(probe.getsockname()[1])
        self.process, self.log = processes.start(
            name,
            [
                *("openssl", "s_server", "-accept", f"127.0.0.1:{self.port}"),
                *("-tls1_2", "-www", "-naccept", "1"),
                *("-cert", directory / "server.pem", "-key", directory / "server.key"),
                *arguments,
            ],
        )
        wait_until(
            lambda: b"ACCEPT" in self.log.read_bytes(),
            f"the server does not start, see {self.log}",
        )

    def finish(self):
        self.process.wait(timeout=LIMIT)
        return self.log.read_text(errors="replace")


def objects(listing, kind):
    """The text of each object of this kind in the list of pkcs11-tool."""
    blocks = re.split(r"^(?=\S.* Object;)", listing, flags=re.MULTILINE)
    return [block for block in blocks if block.startswith(f"{kind} Object;")]


def field(block, name):
    return re.search(rf"^  {name}: +(.+)$", block, flags=re.MULTILINE)[1]


def test(user, card, processes):
    home = user.home
    module = home / ".local/share/steel/libsrb-id-pkcs11.so"
    token = ("pkcs11-tool", "--module", PROXY, "--token-label", TOKEN)

    step = "p11-kit"
    wait_until(
        lambda: TOKEN in user.run(step, "pkcs11-tool", "--module", PROXY, "-L"),
        "the token does not appear",
    )
    modules = user.run(step, "p11-kit", "list-modules")
    check(
        f"module: steel\n    path: {module}\n" in modules,
        "p11-kit does not load the module from the configuration of the user",
    )
    print("ok  p11-kit finds the module through the configuration of the user")

    step = "objects"
    check(not pin_commands(card.new()), "a PIN command without a login")
    listing = user.run(step, *token, "--list-objects")
    certificates = objects(listing, "Certificate")
    check(len(certificates) == 2, "not two certificates")
    check(len(objects(listing, "Public Key")) == 2, "not two public keys")
    check(not objects(listing, "Private Key"), "a private key shows without a login")
    check(not pin_commands(card.new()), "a PIN command without a login")
    print("ok  pkcs11-tool lists the objects without a PIN")

    step = "sign"
    for certificate in certificates:
        identifier = field(certificate, "ID").replace(":", "")
        user.run(
            step,
            *token,
            *("--read-object", "--type", "cert", "--id", identifier),
            *("--output-file", "certificate.der"),
        )
        der = (home / "certificate.der").read_bytes()
        usage = openssl(
            *("x509", "-inform", "der", "-in", home / "certificate.der"),
            *("-noout", "-ext", "keyUsage"),
        )
        if b"Digital Signature" in usage:
            break
    else:
        raise AssertionError("no certificate for login")
    label = field(certificate, "label")
    (home / "public.pem").write_bytes(
        openssl(
            *("x509", "-inform", "der", "-in", home / "certificate.der"),
            *("-noout", "-pubkey"),
        )
    )
    (home / "data").write_bytes(b"data to sign")
    check(not pin_commands(card.new()), "a PIN command without a login")
    user.run(
        step,
        *token,
        *("--login", "--pin", "env:PIN", "--sign", "--id", identifier),
        *("--mechanism", "SHA256-RSA-PKCS"),
        *("--input-file", "data", "--output-file", "signature"),
    )
    commands = card.new()
    check(pin_commands(commands) == [("9000", "correct")], "not exactly one PIN check")
    check(signatures(commands) == ["9000"], "not exactly one signature")
    openssl(
        *("dgst", "-sha256", "-verify", home / "public.pem"),
        *("-signature", home / "signature", home / "data"),
    )
    print("ok  pkcs11-tool logs in and signs, and openssl accepts the signature")

    step = "threads"
    output = user.run(step, "python3", "-B", home / "threads.py", module)
    count = int(re.search(r"^signatures: (\d+)$", output, flags=re.MULTILINE)[1])
    commands = card.new()
    check(pin_commands(commands) == [("9000", "correct")], "not exactly one PIN check")
    check(signatures(commands) == ["9000"] * count, "not one command for a signature")
    print("ok  threads open sessions and sign at the same time, with one login")

    step = "nss"
    database = f"sql:{home}/nssdb"
    (home / "nssdb").mkdir()
    shutil.chown(home / "nssdb", USER, USER)
    user.run(step, "certutil", "-N", "-d", database, "--empty-password")
    listing = user.run(step, "modutil", "-dbdir", database, "-list")
    check("p11-kit-proxy" in listing, "NSS does not load p11-kit")
    check(f"token: {TOKEN}" in listing, "NSS does not see the token")
    for name, trust, file in [
        ("authority", "CT,,", "authority.pem"),
        ("server", "P,,", "server.pem"),
    ]:
        user.run(
            step,
            "certutil",
            "-A",
            *("-d", database, "-n", name, "-t", trust, "-i", home / file),
        )
    check(not pin_commands(card.new()), "a PIN command without a login")
    print("ok  a new NSS database sees the token through p11-kit-proxy")

    # Both certificates of a card have the same name. NSS takes the one with
    # the key usage for a login.
    def browser(step, server, *arguments):
        return Terminal(
            processes,
            user,
            step,
            *(TSTCLNT, "-d", database, "-V", "tls1.2:tls1.2"),
            *("-h", "127.0.0.1", "-p", server.port, "-A", "request", *arguments),
        )

    login = ("-n", f"{TOKEN}:{label}")

    step = "tls-without-client-certificate"
    server = Server(processes, f"server-{step}", home)
    client = browser(step, server)
    client.finish()
    server.finish()
    check(not client.prompts(), "a request for the PIN without a login")
    check(not pin_commands(card.new()), "a PIN command without a login")
    print("ok  a server that asks for no certificate causes no PIN command")

    verify = ("-Verify", "1", "-verify_return_error", "-CAfile", home / "authority.pem")

    step = "tls"
    server = Server(processes, f"server-{step}", home, *verify)
    client = browser(step, server, *login)
    client.enter(1, PIN)
    page = client.finish()
    check(client.prompts() == 1, "not exactly one request for the PIN")
    log = server.finish()
    check("depth=0 " in log and "verify error" not in log, "the server refuses it")
    check("Protocol  : TLSv1.2" in page, "the connection is not TLS 1.2")
    received = re.search(
        r"Client certificate\n.*?(-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----)",
        page,
        flags=re.DOTALL,
    )
    check(received, "the server received no certificate")
    check(
        ssl.PEM_cert_to_DER_cert(received[1]) == der,
        "the server received another certificate",
    )
    commands = card.new()
    check(pin_commands(commands) == [("9000", "correct")], "not exactly one PIN check")
    check(signatures(commands) == ["9000"], "not exactly one signature")
    print("ok  NSS logs in to a TLS 1.2 server with the login certificate")

    step = "wrong-pin-pkcs11-tool"
    output = user.run(
        step,
        *token,
        *("--login", "--pin", "env:WRONG_PIN", "--list-objects"),
        fails=True,
    )
    check("CKR_PIN_INCORRECT" in output, "not the error for a wrong PIN")
    check(
        pin_commands(card.new()) == [("63C2", "wrong")],
        "a wrong PIN does not use exactly one attempt",
    )
    print("ok  a wrong PIN in pkcs11-tool is one PIN command")

    # NSS asks again after each failure. It must send no PIN by itself.
    step = "wrong-pin-nss"
    server = Server(processes, f"server-{step}", home, *verify)
    client = browser(step, server, *login)
    client.enter(1, "12")
    client.wait_for_prompt(2)
    check(not pin_commands(card.new()), "a PIN with a wrong format reaches the card")
    client.enter(2, WRONG_PIN)
    client.wait_for_prompt(3)
    # The user gives up.
    client.close()
    check("depth=0 " not in server.finish(), "the server received a certificate")
    commands = card.new()
    check(
        pin_commands(commands) == [("63C1", "wrong")],
        "a wrong PIN does not use exactly one attempt",
    )
    check(not signatures(commands), "a signature after a wrong PIN")
    print("ok  a wrong PIN that the user types in NSS is one PIN command")

    check(pin_commands(card.all()) == ALL_PIN_COMMANDS, "other PIN commands")
    print("ok  the card got no other PIN command")


def prepare(home):
    """The files of the user: the module as the application installs it, the
    certificate of the server and the program with the threads."""
    module = home / ".local/share/steel/libsrb-id-pkcs11.so"
    module.parent.mkdir(parents=True)
    shutil.copyfile(MODULE, module)
    # The user of the browser cannot read the repository.
    shutil.copyfile(Path(__file__).with_name("threads.py"), home / "threads.py")
    configuration = home / ".config/pkcs11/modules/steel.module"
    configuration.parent.mkdir(parents=True)
    configuration.write_text(f"module: {module}\ncritical: no\n")
    openssl(
        *("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2"),
        *("-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1"),
        *("-keyout", home / "server.key", "-out", home / "server.pem"),
    )
    (home / "request").write_bytes(b"GET / HTTP/1.0\r\n\r\n")
    for path in [home, *home.rglob("*")]:
        shutil.chown(path, USER, USER)


def start(processes, home):
    """The card service and the virtual card. Gives the list of the commands."""
    processes.start("pcscd", ["pcscd", "--foreground", "--disable-polkit"])
    commands = OUTPUT / "card.jsonl"
    # The real card keeps the PIN check when a program selects the application
    # again. The module needs this: NSS asks for the token after the login, and
    # the module selects the application for the answer.
    card, log = processes.start(
        "vcard",
        [
            *(VCARD, "--scenario", "login-survives-selection"),
            *("--log", commands, "--ca", home / "authority.der"),
        ],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    )
    os.set_blocking(card.stdout.fileno(), False)
    wait_until(
        lambda: card.stdout.read() == b"inserted\n",
        f"the virtual card does not start, see {log}",
    )
    openssl(
        *("x509", "-inform", "der", "-in", home / "authority.der"),
        *("-out", home / "authority.pem"),
    )
    return Commands(commands)


def leaks():
    """The files of the output that contain a PIN, as text or as bytes in hex."""
    patterns = []
    for pin in (PIN, WRONG_PIN):
        patterns.append(rf"(?<![0-9A-Za-z]){pin}(?![0-9A-Za-z])")
        patterns.append("[ :]?".join(f"3{digit}" for digit in pin))
    pattern = re.compile("|".join(patterns).encode())
    return [path for path in OUTPUT.iterdir() if pattern.search(path.read_bytes())]


def main():
    # So that `finally` also runs after the time limit.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit("stack: time limit"))
    processes = Processes()
    failed = True
    with tempfile.TemporaryDirectory() as directory:
        home = Path(directory)
        try:
            prepare(home)
            card = start(processes, home)
            test(User(home), card, processes)
            failed = False
        except (AssertionError, subprocess.SubprocessError) as error:
            print(f"stack: {error}", file=sys.stderr)
        finally:
            processes.stop()
    if leaked := leaks():
        names = ", ".join(path.name for path in leaked)
        print(f"stack: a PIN is in {names}", file=sys.stderr)
        failed = True
    else:
        print("ok  no file of the output contains a PIN")
    sys.exit(1 if failed else 0)


main()
