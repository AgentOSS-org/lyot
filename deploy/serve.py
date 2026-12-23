"""Linux lifecycle for the three loopback services shipped in the lyot-server binary."""
import argparse
from contextlib import contextmanager
import fcntl
import hashlib
from http.client import HTTPConnection, HTTPException
import json
import os
from pathlib import Path
import re
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
HOST = "127.0.0.1"
ENV = os.environ


def setting(name, default=None):
    """Use Lyot settings first. The old launcher state stays under its own name."""
    return ENV.get("LYOT_" + name, ENV.get("FIELDKEEP_" + name, default))


def data_home():
    explicit = setting("HOME")
    if explicit is not None:
        return Path(explicit)
    base = Path(ENV.get("XDG_DATA_HOME") or Path.home()/".local/share")
    current, legacy = base/"lyot", base/"fieldkeep"
    # Never follow a final symlink or treat denied access as a missing directory.
    if not base.is_absolute():
        raise RuntimeError("Use an absolute XDG_DATA_HOME.")
    try:
        current.lstat()
    except FileNotFoundError:
        try:
            legacy.lstat()
        except FileNotFoundError:
            return current
        return legacy
    return current


def options(service):
    app = service == "app"
    prefix = "" if app else f"{service.upper()}_"
    port = {"app":7631, "team":17731, "site":8631}[service]
    state = Path(ENV.get("XDG_STATE_HOME") or Path.home()/".local/state")/"lyot"/service
    p = argparse.ArgumentParser(prog=f"./deploy-{service}.sh", allow_abbrev=False,
        description="Stage and health-check the local " + {"app":"private dashboard.", "site":"website preview.", "team":"team daemon."}[service])
    p.add_argument("--port", type=int, default=setting(prefix+"PORT", port), help=f"default {port}")
    p.add_argument("--listen", default=setting(prefix+"HOST", HOST), help="127.0.0.1 only")
    p.add_argument("--state-dir", type=Path, default=ENV.get("LYOT_"+prefix+"STATE_DIR", state),
                   help="private directory for releases and process state")
    if app:
        p.add_argument("--workspace", default=setting("WORKSPACE"))
    if service == "team":
        p.add_argument("--project", default=setting("PROJECT", "default"))
    source = p.add_mutually_exclusive_group()
    source.add_argument("--no-build", action="store_true", help="reuse the local executable")
    source.add_argument("--binary", type=Path, help="stage this trusted lyot-server executable")
    action = p.add_mutually_exclusive_group()
    action.add_argument("--dry-run", action="store_true", help="check port and print plan without changes")
    action.add_argument("--stop", action="store_true", help="stop only the tracked process")
    action.add_argument("--status", "--check", action="store_true", help="check the tracked process and health")
    action.add_argument("--rollback", action="store_true", help="return to the previous staged configuration")
    p.add_argument("--foreground", action="store_true", help="supervise until interrupted")
    p.add_argument("--restart", action="store_true", help="force a fresh session even if unchanged")
    a = p.parse_args(sys.argv[2:])
    if sys.version_info < (3, 11) or not hasattr(os, "pidfd_open") or not hasattr(signal, "pidfd_send_signal"):
        p.error("requires Linux pidfds and Python 3.11 or newer")
    if a.listen != HOST or not 1 <= a.port <= 65535:
        p.error("use 127.0.0.1 and a port between 1 and 65535")
    if app and a.workspace is not None and not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,95}", a.workspace):
        p.error("invalid workspace")
    if service == "team" and not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,95}", a.project):
        p.error("invalid project")
    if (a.stop or a.status or a.rollback) and (a.foreground or a.restart or a.binary or a.no_build):
        p.error("do not combine lifecycle checks with launch options")
    return a


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def probe(port):
    conn = HTTPConnection(HOST, port, timeout=1)
    try:
        conn.request("GET", "/healthz")
        r = conn.getresponse()
        return r.status == 200 and json.loads(r.read(512)).get("status") == "ok"
    except (OSError, HTTPException, ValueError, AttributeError):
        return False
    finally:
        conn.close()


class PortConflict(RuntimeError):
    pass


def preflight(port):
    with socket.socket() as s:
        try:
            s.bind((HOST, port))
        except OSError as e:
            raise PortConflict(f"{HOST}:{port} unavailable. Existing listeners left untouched.") from e


def birth(pid):
    # Field 22 follows a parenthesized command name, which may itself contain spaces.
    return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]


def executable(state, service, config):
    sha = config["sha256"]
    if not re.fullmatch("[0-9a-f]{64}", sha):
        raise RuntimeError("Invalid staged digest.")
    return state / f"{service}-{sha}"


def tracked(record, service):
    if not record.exists():
        return None
    info = json.loads(record.read_text())
    pid, cfg = info["pid"], info["config"]
    if service != "site":
        cfg["home"] = str(Path(cfg["home"]))
    if type(pid) is not int or pid <= 1:
        raise RuntimeError("Invalid process record.")
    try:
        fd = os.pidfd_open(pid)
    except ProcessLookupError:
        return None
    try:
        if select.select([fd], [], [], 0)[0] or birth(pid) != info["birth"]:
            os.close(fd)
            return None
        expected = executable(record.parent, service, cfg)
        if os.readlink(f"/proc/{pid}/exe") != str(expected) or digest(expected) != cfg["sha256"]:
            raise RuntimeError("Process identity mismatch. Refusing to signal it.")
        return fd, info
    except BaseException:
        os.close(fd)
        raise


def stop(fd):
    try:
        signal.pidfd_send_signal(fd, signal.SIGTERM)
    except ProcessLookupError:
        return
    if not select.select([fd], [], [], 8)[0]:
        raise RuntimeError("Still shutting down. Retry --status before making changes.")


def stage(source, state, service, cfg):
    dest = executable(state, service, cfg)
    if dest.exists():
        if dest.is_symlink() or digest(dest) != cfg["sha256"]:
            raise RuntimeError("Unexpected staged executable.")
        return
    with tempfile.NamedTemporaryFile(dir=state, delete=False) as tmp:
        path = Path(tmp.name)
    try:
        shutil.copyfile(source, path)
        path.chmod(0o700)
        if digest(path) != cfg["sha256"]:
            raise RuntimeError("Binary changed during staging.")
        path.replace(dest)
    finally:
        path.unlink(missing_ok=True)


def check_server(binary):
    # Role detection prevents operator error. Only run trusted executables.
    try:
        result = subprocess.run(
            [binary.absolute(), "doctor", "--json"], stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=10, check=True,
            env={"PATH": os.defpath},
        )
        report = json.loads(result.stdout)
        if (isinstance(report, dict) and report.get("ok") is True
                and report.get("role") == "server"):
            return
    except (OSError, ValueError, subprocess.SubprocessError):
        pass
    raise RuntimeError("Expected lyot-server with a successful server doctor. "
                       "For a legacy service, use --stop before upgrading.")


def launch(record, service, cfg, previous):
    port = cfg["port"]
    binary = executable(record.parent, service, cfg)
    args = [binary, "site" if service == "site" else "ui", "--port", str(port)]
    # Only this service's resolved settings go to the child. The launcher
    # can run in a shell that has a client token from either generation.
    env = {key: value for key, value in ENV.items()
           if not key.startswith(("LYOT_", "FIELDKEEP_"))}
    if service == "team":
        args = [binary, "team", "serve", "--port", str(port)]
        env.update(LYOT_HOME=cfg["home"], LYOT_PROJECT=cfg["project"])
    if service == "app":
        env.update(LYOT_HOME=cfg["home"], LYOT_WORKSPACE=cfg["workspace"])
    proc = subprocess.Popen(args, env=env, start_new_session=True, stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        # Read the startup link once. Never put it in logs, metadata or a health request.
        with proc.stdout as pipe:
            deadline = time.monotonic() + 12
            line = bytearray()
            while b"\n" not in line and len(line) < 512:
                if not select.select([pipe], [], [], max(0, deadline - time.monotonic()))[0]:
                    raise RuntimeError("Startup timed out.")
                chunk = os.read(pipe.fileno(), 512)
                if not chunk:
                    break
                line.extend(chunk)
            url = line.decode().strip()
        origin = f"http://{HOST}:{port}/"
        suffix = r"[#?]key=[0-9a-f]{64}" if service == "app" else ""
        if not re.fullmatch(re.escape(origin)+suffix, url) or not probe(port) or proc.poll() is not None:
            raise RuntimeError("Startup or health check failed. Check the binary, port and data permissions.")
        if os.readlink(f"/proc/{proc.pid}/exe") != str(binary):
            raise RuntimeError("Started executable does not match the staged release.")
        info = dict(pid=proc.pid, birth=birth(proc.pid), config=cfg, previous=previous)
        with tempfile.NamedTemporaryFile(mode="w", dir=record.parent, delete=False) as f:
            path = Path(f.name)
            try:
                json.dump(info, f)
                f.flush()
                path.replace(record)
            finally:
                path.unlink(missing_ok=True)
        return proc, url
    except BaseException:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        raise


def prepare(service, a, state, identity):
    bundled = ROOT/"lyot-server"
    package = not (ROOT/"Cargo.toml").is_file()
    source = a.binary or (bundled if package else ROOT/"target/release/lyot-server")
    build = not (a.binary or a.no_build or package)
    if build and not a.dry_run:
        # All services embed assets in the same executable. Serialize build output.
        with (ROOT/"scripts/build.sh").open() as script:
            fcntl.flock(script, fcntl.LOCK_EX)
            subprocess.run([script.name], cwd=ROOT, check=True, stdout=sys.stderr)
    if not (build and a.dry_run) and not (source.is_file() and os.access(source, os.X_OK)):
        raise RuntimeError("Missing lyot-server. Build first or supply --binary PATH.")
    cfg = dict(port=a.port, sha256="pending" if build and a.dry_run else digest(source), **identity)
    if a.dry_run:
        if not build:
            check_server(source)
        print(f"[dry-run] service=lyot-{service} listen={HOST}:{a.port} port_preflight=ok")
        print(f"[dry-run] state_dir={state} source_bin={source} build={build} config={json.dumps(cfg)}")
    return source, cfg


def deploy(service, a, state):
    record = state / f"{service}.json"
    old = tracked(record, service)
    current = old[1]["config"] if old else None
    previous = old[1].get("previous") if old else None
    identity = {}
    if service in {"team", "app"}:
        home = data_home()
        if not home.is_absolute():
            raise RuntimeError("Use an absolute LYOT_HOME.")
        identity["home"] = str(home)
        if service == "app":
            identity["workspace"] = a.workspace or (current["workspace"] if current else "default")
        else:
            identity["project"] = a.project
        for key, value in identity.items():
            if current and current[key] != value:
                raise RuntimeError(
                    f"Another {key} owns this state directory. "
                    "Match its settings or choose a separate --state-dir and port."
                )
    if a.status:
        if not old or not probe(current["port"]):
            raise RuntimeError(f"{service} is stopped or unhealthy.")
        project = f" project={a.project}" if service == "team" else ""
        if service == "app":
            project = f' workspace={current["workspace"]}'
        print(f'{service} healthy pid={old[1]["pid"]} listen={HOST}:{current["port"]}{project} sha256={current["sha256"]}')
        return
    if a.stop:
        if old:
            stop(old[0])
        record.unlink(missing_ok=True)
        print(f"{service} stopped")
        return
    if current:
        # A failed upgrade must never relaunch a legacy or client executable.
        check_server(executable(state, service, current))
    if a.rollback:
        if not previous:
            raise RuntimeError("No previous release for this running service.")
        cfg = previous
        if (type(cfg["port"]) is not int or not 1 <= cfg["port"] <= 65535
                or any(cfg[key] != value for key, value in identity.items())):
            raise RuntimeError("Invalid previous configuration.")
        source = executable(state, service, cfg)
        if not source.is_file() or not os.access(source, os.X_OK):
            raise RuntimeError("Previous staged executable unavailable.")
        if cfg["port"] != current["port"]:
            preflight(cfg["port"])
    else:
        if not current or a.port != current["port"]:
            preflight(a.port)
        elif a.dry_run and not probe(a.port):
            raise RuntimeError("Tracked service is unhealthy. Check --status or --stop.")
        source, cfg = prepare(service, a, state, identity)
        if a.dry_run:
            return
    if current == cfg and not (a.restart or a.foreground) and probe(a.port):
        if service == "app":
            print("app already healthy. Use the original private link or rerun this command with --restart for a new link.")
        else:
            print(f"{service} already healthy at {HOST}:{a.port}. Use --restart for a fresh session.")
        return
    stage(source, state, service, cfg)
    check_server(executable(state, service, cfg))
    if old:
        stop(old[0])
        record.unlink(missing_ok=True)
    try:
        proc, url = launch(record, service, cfg, current if cfg != current else previous)
    except Exception as exc:
        if current:
            try:
                _, url = launch(record, service, current, previous)
            except Exception as fallback:
                raise RuntimeError(f"{exc} Rollback failed. {fallback}") from fallback
            print(url, flush=True)
            raise RuntimeError(f"{exc} Restored previous release.") from exc
        raise
    if a.foreground:
        def forward(sig, frame):
            proc.send_signal(sig)
        signal.signal(signal.SIGTERM, forward)
        signal.signal(signal.SIGINT, forward)
    print(url, flush=True)
    print(f"{service} healthy pid={proc.pid}. " +
          ("Open the entire private URL above, including the key, within five minutes. Keep it private." if service == "app" else "Loopback only."),
          file=sys.stderr)
    return proc


@contextmanager
def locked(state):
    lock = os.open(state, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield
    finally:
        os.close(lock)


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in {"site", "app", "team"}:
        raise RuntimeError("Use deploy-app.sh, deploy-team.sh or deploy-site.sh.")
    service = sys.argv[1]
    a = options(service)
    os.umask(0o077)
    state = a.state_dir.absolute()
    if state.resolve() != state:
        raise RuntimeError("Use a state directory without symlinks or parent components.")
    if not state.exists():
        if a.dry_run or a.stop or a.status or a.rollback:
            return deploy(service, a, state)
        preflight(a.port)
    state.mkdir(mode=0o700, parents=True, exist_ok=True)
    st = state.lstat()
    if not state.is_dir() or st.st_uid != os.getuid() or st.st_mode & 0o077:
        raise RuntimeError("Use a private 0700 state directory without symlinks.")
    with locked(state):
        proc = deploy(service, a, state)
    if a.foreground and proc:
        status = proc.wait()
        # A concurrent restart may have installed a replacement while we waited.
        with locked(state):
            record = state / f"{service}.json"
            if record.exists() and json.loads(record.read_text())["pid"] == proc.pid:
                record.unlink()
        return status


if __name__ == "__main__":
    try:
        sys.exit(main())
    except PortConflict as error:
        print(f"lyot deploy failed. {error}", file=sys.stderr)
        sys.exit(2)
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f"lyot deploy failed. {error}")
