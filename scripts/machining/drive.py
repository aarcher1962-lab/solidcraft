#!/usr/bin/env python3
"""Runs the built app on a virtual screen, with a tool library and settings of its own, and opens
the Machining workspace on the sample plate, for looking at a change.

  drive.py OUT_DIR            start, make a setup, add a 3D Parallel, simulate; pictures in OUT_DIR
  drive.py OUT_DIR STEPS.py   the same start and setup, then the steps in STEPS.py instead

STEPS.py is plain Python that can use everything defined here, for example:

  click("button:machining.scallop")        a ribbon button
  click("dialog::Geometry"); shot("geometry")
  print(names("dialog:"))                  what can be clicked
  print(run("machining.project"))          any command, as data

Linux only: needs Xvfb and libxkbcommon-x11-0. Build first: scripts/machining/check.sh build
"""
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
APP = os.path.join(ROOT, "target", "debug", "solidcraft")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def start_screen():
    """A virtual screen of our own; Xvfb picks a free number and says which."""
    r, w = os.pipe()
    p = subprocess.Popen(["Xvfb", "-displayfd", str(w), "-screen", "0", "1600x1000x24"], pass_fds=[w],
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    os.close(w)
    with os.fdopen(r) as f:
        number = f.readline().strip()
    if not number:
        sys.exit("Xvfb did not start")
    return p, ":" + number


def call(method, params=None):
    call.n += 1
    msg = {"id": call.n, "method": method, "params": params or {}}
    if call.n == 1:
        msg["token"] = call.token
    call.sock.sendall((json.dumps(msg) + "\n").encode())
    line = call.lines.readline()
    if not line:
        raise SystemExit(f"the app closed during {method}: see {call.log}")
    return json.loads(line)


call.n = 0


def handles(prefix=""):
    return call("ui.handles", {"prefix": prefix}).get("result") or []


def names(prefix=""):
    return [x["name"] for x in handles(prefix)]


def at(x, y, wait=0.6):
    call("ui.click", {"x": x, "y": y})
    time.sleep(wait)


def click(name, wait=1.0):
    found = handles(name)
    if not found:
        raise SystemExit(f"nothing to click named {name!r}; try names({name.split(':')[0] + ':'!r})")
    at(found[0]["x"], found[0]["y"], wait)


def hover(x, y, wait=1.0):
    call("ui.move", {"x": x, "y": y})
    time.sleep(wait)


def key(k, wait=0.3):
    call("ui.key", {"key": k})
    time.sleep(wait)


def typ(text):
    for c in text:
        call("ui.text", {"text": c})
        time.sleep(0.05)


def choose(label, option):
    """Picks an option of a dialog's drop-down."""
    click("dialog:" + label)
    click(f"dialog:{label}:{option}")


def run(command, params=None):
    """Runs a command; its result, or stops with the refusal."""
    r = call("engine.execute", {"command": command, "params": params or {}})
    if r.get("error"):
        raise SystemExit(f"{command}: {r['error']}")
    return r.get("result")


def shot(name):
    path = os.path.join(OUT, name + ".png")
    r = call("ui.screenshot", {"path": path})
    time.sleep(0.8)
    print("picture" if r.get("ok") else "NO PICTURE", path)


def open_machining():
    """The Machining workspace, with a setup on the sample plate."""
    for _ in range(40):  # the first frames can take a while on a busy machine
        if handles("ribbon:workspace"):
            break
        time.sleep(0.5)
    for end in (":Close", ":Discard all", ":Later"):
        for x in [x for x in handles() if x["name"].endswith(end)][:1]:
            at(x["x"], x["y"])
    click("ribbon:workspace")
    click("menu:ui.workspace.machining", 1.5)
    # The Setup dialog opens by itself on the only body showing.
    if not handles("dialog:ok"):
        click("button:machining.project", 1.5)
    click("dialog:ok", 1.5)
    if not run("machining.project")["setups"]:
        raise SystemExit("no setup was made")


def main():
    if not os.access(APP, os.X_OK):
        sys.exit("build the app first: scripts/machining/check.sh build")
    home = tempfile.mkdtemp(prefix="machining-app-")
    call.log = os.path.join(OUT, "app.log")
    screen, display = start_screen()
    app = None
    try:
        port = free_port()
        # A new home each time would count as a new user each time, so no usage statistics.
        env = dict(os.environ, DISPLAY=display, XDG_DATA_HOME=home, XDG_CONFIG_HOME=home, DO_NOT_TRACK="1", SOLIDCRAFT_UPDATE_CHECK="0")
        env.pop("WAYLAND_DISPLAY", None)
        with open(call.log, "w") as log:
            app = subprocess.Popen([APP, "--sample", "--control", str(port)], cwd=ROOT, env=env, stdout=log, stderr=log)
        token = os.path.join(home, "solidcraft", "control", f"{port}.token")
        for _ in range(60):
            if app.poll() is not None:
                sys.exit(f"the app stopped at once: see {call.log}")
            try:
                call.sock = socket.create_connection(("127.0.0.1", port), timeout=60)
                with open(token) as f:
                    call.token = f.read().strip()
                break
            except OSError:
                time.sleep(0.5)
        else:
            sys.exit("the app did not answer")
        call.lines = call.sock.makefile("r")
        time.sleep(3)
        open_machining()
        shot("setup")
        if len(sys.argv) > 2:
            with open(sys.argv[2]) as f:
                exec(compile(f.read(), sys.argv[2], "exec"), globals())
        else:
            run("machining.parallel")
            click("button:machining.scallop", 1.5)
            shot("dialog")
            click("dialog:cancel")
            click("button:machining.simulate", 8)
            shot("simulation")
        with open(call.log) as f:
            if "panicked" in f.read():
                sys.exit(f"the app panicked: see {call.log}")
        print("done")
    finally:
        for p in (app, screen):
            if p and p.poll() is None:
                p.send_signal(signal.SIGTERM)
                try:
                    p.wait(10)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()
        shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    OUT = os.path.abspath(sys.argv[1])
    os.makedirs(OUT, exist_ok=True)
    main()
