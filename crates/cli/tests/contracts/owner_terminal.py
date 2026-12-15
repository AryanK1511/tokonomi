import errno
import http.client
import json
import os
import pathlib
import pty
import re
import select
import signal
import socket
import subprocess
import sys
import termios
import time

with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    host, port = sock.getsockname()
config = pathlib.Path("config.json").absolute()
config.write_text(json.dumps({"hub": {"server": {"url": f"http://{host}:{port}"}}}))
command = [sys.argv[1], "hub", "--db", str(config.with_name("tokonomi.sqlite")), "--config", str(config)]
serve = [*command, "serve", "--no-scan"]
code_pattern = rb"(?<![\w-])[\w-]{43}(?![\w-])"


def call(method, path, status, body=None, cookie=""):
    conn = http.client.HTTPConnection(host, port, timeout=3)
    try:
        conn.request(method, "/api/v1/auth/" + path, json.dumps(body) if body else None,
                     {"Content-Type": "application/json", "X-Tokonomi-Request": "1", "Cookie": cookie})
        response = conn.getresponse()
        assert response.status == status, (path, response.status, status)
        return response.getheader("Set-Cookie", "").split(";")[0], response.read()
    finally:
        conn.close()


def ready():
    for _ in range(100):
        try:
            with socket.create_connection((host, port), timeout=0.1):
                return
        except OSError:
            time.sleep(0.05)
    raise AssertionError("Hub did not start")


def terminal(args, success=True, answers=()):
    pid, fd = pty.fork()
    if not pid:
        os.execv(command[0], args)
    output = b""
    sent = 0
    last_prompt = 0
    deadline = time.monotonic() + 6
    try:
        while time.monotonic() < deadline:
            if not select.select([fd], [], [], 0.05)[0]:
                # The CLI can disable echo just after writing the prompt.
                if sent < len(answers) and output[last_prompt:].strip():
                    if not (termios.tcgetattr(fd)[3] & termios.ECHO):
                        os.write(fd, answers[sent] + b"\n")
                        last_prompt = len(output)
                        sent += 1
                continue
            try:
                chunk = os.read(fd, 4096)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                break
            if not chunk:
                break
            output += chunk
            if args == serve and re.search(code_pattern, output):
                ready()
                os.kill(pid, signal.SIGTERM)
                break
        else:
            raise AssertionError("missing terminal prompt or Setup Code")
        for _ in range(100):
            done, status = os.waitpid(pid, os.WNOHANG)
            if done:
                pid = None
                assert (status == 0) == success, (args[-1], status)
                assert sent == len(answers)
                assert all(value not in output for value in answers)
                return output
            time.sleep(0.05)
        raise AssertionError("command did not exit")
    finally:
        os.close(fd)
        if pid:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)


def issue(args):
    found = re.findall(code_pattern, terminal(args))
    assert len(found) == 1
    return found[0].decode()


terminal([*command, "reset-password"], success=False)
initial = issue(serve)
code = issue([*command, "setup-code"])
assert initial != code
for action in ("setup-code", "reset-password"):
    result = subprocess.run([*command, action], capture_output=True, timeout=5)
    assert result.returncode != 0
    assert not re.search(code_pattern, result.stdout + result.stderr)

hub = subprocess.Popen(serve, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
try:
    ready()
    credentials = dict(email="owner@example.test", password="Password1")
    call("POST", "setup", 401, dict(credentials, name="Owner", setup_code=initial))
    cookie, _ = call("POST", "setup", 201, dict(credentials, name="Owner", setup_code=code))
    assert cookie
    terminal([*command, "setup-code"], success=False)
    reset = [*command, "reset-password"]
    terminal(reset, False, [b"Mismatch1", b"Mismatch2"])
    _, account = call("GET", "account", 200, cookie=cookie)
    other, _ = call("POST", "login", 200, credentials)
    assert other and other != cookie
    terminal(reset, True, [b"Changed42", b"Changed42"])
    call("GET", "account", 401, cookie=cookie)
    call("GET", "account", 401, cookie=other)
    call("POST", "login", 401, credentials)
    new, _ = call("POST", "login", 200, dict(credentials, password="Changed42"))
    assert json.loads(call("GET", "account", 200, cookie=new)[1]) == json.loads(account)
finally:
    hub.terminate()
    try:
        out, err = hub.communicate(timeout=5)
    except subprocess.TimeoutExpired:
        hub.kill()
        hub.wait()
        raise
assert not re.search(code_pattern, out + err)
for secret in (initial, code, "Password1", "Changed42", cookie.split("=")[1]):
    assert secret.encode() not in out + err + config.read_bytes()
