"""Optional Linux test of authenticated SSH forwarding on one host. See docs/deploy.md."""
import asyncio
import json
import os
from pathlib import Path
import socket
import sys
import tempfile

import asyncssh

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from team_demo import CHECKS, sandbox

HOST = "127.0.0.1"
CLIENT = Path("/mnt")  # Private bind mount inside the client's namespace only.


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


async def client(binary, port, pending):
    async def run(user, *args, success=True, data=b""):
        env = dict(os.environ, LYOT_PROJECT="builds", LYOT_TEAM_PORT=str(port),
                   LYOT_HOME=str(CLIENT/user), LYOT_TEAM_TOKEN_FILE=str(CLIENT/f"{user}.token"))
        proc = await asyncio.create_subprocess_exec(binary, "--json", *args, env=env,
                    stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
        out, err = await proc.communicate(data)
        check((proc.returncode == 0) == success, f"Unexpected exit {proc.returncode} for {args}")
        return json.loads(out if success else err)

    # The inherited TCP connection crosses the namespace boundary. All Lyot
    # traffic must enter through a fresh 127.0.0.1 listener in this namespace.
    with socket.fromfd(0, socket.AF_INET, socket.SOCK_STREAM) as transport:
        offline = await run("bob", "team", "state", success=False)
        check("Cannot reach" in offline["error"]["message"], "Unexpected pre-tunnel error")
        pinned = asyncssh.read_public_key(CLIENT/"host.pub")
        async with asyncssh.connect(HOST, sock=transport, username="member", config=None,
                known_hosts=([pinned], [], []), client_keys=[CLIENT/"key"], agent_path=None) as ssh:
            async with await ssh.forward_local_port(HOST, port, HOST, port):
                state = await run("bob", "team", "state")
                check(state["role"] == "reader", "Reader authentication failed")
                denied = await run("bob", "team", "approve", pending, success=False)
                check("403" in denied["error"]["message"], "Reader was not refused by the server")
                await run("riley", "team", "approve", pending)
                sync = await run("bob", "team", "sync")
                check(sync["profiles"][0]["team"] == 2, "Missing published revision")
    offline = await run("bob", "team", "sync", success=False)
    check("Cannot reach" in offline["error"]["message"], "Unexpected post-tunnel error")
    local = await run("bob", "ci.checks", data=CHECKS)
    rows = json.loads(local["output"]["text"])["rows"]
    check(["lint", "failed", 7843] in rows, "Synced profile unavailable offline")


async def simulate(binary, team, directory):
    pending = str(team.seed())
    port = int(team.port)
    key = asyncssh.generate_private_key("ssh-ed25519")
    host = asyncssh.generate_private_key("ssh-ed25519")
    key.write_private_key(directory/"key")
    host.write_public_key(directory/"host.pub")
    for user in ("riley", "bob"):
        (directory/f"{user}.token").write_text(team.tokens[user])

    class ForwardOnly(asyncssh.SSHServer):
        def public_key_auth_supported(self):
            return True

        def validate_public_key(self, username, public_key):
            return username == "member" and public_key == key.convert_to_public()

        def connection_requested(self, dest_host, dest_port, orig_host, orig_port):
            return (dest_host, dest_port) == (HOST, port)

    async with asyncssh.listen(HOST, 0, config=None, server_factory=ForwardOnly,
                               server_host_keys=[host]) as server:
        with socket.create_connection((HOST, server.get_port()), timeout=5) as transport:
            proc = await asyncio.create_subprocess_exec(
                "bwrap", "--die-with-parent", "--unshare-pid", "--unshare-user", "--unshare-net",
                "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--bind", directory, CLIENT,
                "--chdir", CLIENT, "--setenv", "HOME", CLIENT, sys.executable, "-IB", Path(__file__).resolve(),
                "--client", binary, str(port), pending, stdin=transport)
            try:
                check(await asyncio.wait_for(proc.wait(), timeout=60) == 0, "Tunnel test client failed")
            finally:
                if proc.returncode is None:
                    proc.kill()
                    await proc.wait()


if __name__ == "__main__":
    if sys.argv[1:2] == ["--client"]:
        asyncio.run(client(sys.argv[2], int(sys.argv[3]), sys.argv[4]))
    else:
        binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT/"target/release/lyot"
        os.umask(0o077)
        with tempfile.TemporaryDirectory() as home:
            path = os.environ["PATH"]
            os.environ.clear()
            os.environ.update(HOME=home, PATH=path)
            with sandbox(binary) as team:
                asyncio.run(simulate(binary, team, Path(home)))
        print("Local SSH simulation passed. Reader denied approval, reviewer approved, reader synced v2.")
        print("Tunnel closed. Offline filtering retained run 7843. Disposable services and keys removed.")
