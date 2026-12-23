"""Exercise the website-only executable on ephemeral loopback ports, without DNS."""
from contextlib import contextmanager
import hashlib
import http.client
import json
from pathlib import Path
import re
import selectors
import subprocess
import sys
import unittest
import xml.etree.ElementTree as ET


BINARY = Path(sys.argv.pop(1) if len(sys.argv) > 1 else 'target/release/lyot-site').resolve()
PUBLIC = "lyot.dev"
STAGING = "staging-web.lyot.dev"


@contextmanager
def origin(domain):
    with subprocess.Popen([BINARY, "--public-url", "https://" + domain],
                          stdout=subprocess.PIPE, text=True) as proc:
        try:
            with selectors.DefaultSelector() as ready:
                ready.register(proc.stdout, selectors.EVENT_READ)
                if not ready.select(8):
                    raise TimeoutError("Origin didn't start")
            url = proc.stdout.readline().split()[1]
            address = url.removeprefix("http://")
            if not address.startswith("127.0.0.1:"):
                raise RuntimeError("Expected a loopback listener")

            def request(path, host=domain, method="GET"):
                client = http.client.HTTPConnection(address, timeout=5)
                try:
                    client.request(method, path, headers={"Host":host or address})
                    result = client.getresponse()
                    data = result.read()
                    return result.status, result.headers, data
                finally:
                    client.close()
            yield request
        finally:
            proc.terminate()
            try:
                proc.wait(3)
            except subprocess.TimeoutExpired:
                proc.kill()


class Website(unittest.TestCase):
    def test_pages_assets_and_metadata(self):
        with origin(PUBLIC) as get:
            pages = ["/", "/agents", "/features", "/teams", "/docs", "/security", "/privacy"]
            sitemap = ET.fromstring(get("/sitemap.xml")[2])
            self.assertEqual({loc.text for loc in sitemap.findall(".//{*}loc")},
                             {"https://lyot.dev"+path for path in pages})
            self.assertIn(b"Allow: /", get("/robots.txt")[2])
            assets = {"/brand/og-card.png", "/brand/font-license.txt"}
            for path in pages:
                code, heads, data = get(path)
                self.assertEqual(code, 200, path)
                self.assertIsNone(heads["Set-Cookie"])
                self.assertIsNone(heads["X-Robots-Tag"])
                self.assertEqual(heads["X-Content-Type-Options"], "nosniff")
                self.assertEqual(heads["Cross-Origin-Opener-Policy"], "same-origin")
                self.assertIn("usb=()", heads["Permissions-Policy"])
                self.assertIn("form-action 'none'", heads["Content-Security-Policy"])
                self.assertIn("frame-ancestors 'none'", heads["Content-Security-Policy"])
                self.assertIn('rel="canonical" href="https://lyot.dev'+path+'"', data.decode())
                self.assertNotRegex(data, rb"example.test|/api/interest|<form|local-only-->|local preview")
                self.assertEqual(get(path, method="HEAD")[2], b"")
                assets.update(re.findall(r'(?:src|href|srcset)="(/(?:assets|brand)/[^"]+)"', data.decode()))
            for path in sorted(assets):
                code, heads, data = get(path)
                self.assertEqual(code, 200, path)
                self.assertTrue(data, path)
                if path.startswith("/assets/"):
                    self.assertIn("immutable", heads["Cache-Control"])
                if path.endswith(".css"):
                    for url in re.findall(r'url\((/assets/[^)]+)\)', data.decode()):
                        self.assertEqual(get(url)[0], 200, url)
            self.assertIn(b"8826", get("/llms.txt")[2])
            self.assertIn(b"7843", get("/")[2])

    def test_downloads(self):
        with origin(PUBLIC) as get:
            status, _, page = get("/downloads")
            self.assertEqual(status, 200)
            self.assertIn(b'rel="canonical" href="https://get.lyot.dev/"', page)
            self.assertIn(b'href="https://lyot.dev/docs#build">Install Lyot on Linux</a>', page)
            self.assertNotIn(b"install.sh", page)
            files = {}
            for name in ("build-report.json", "build-errors.json", "build-runs.json"):
                path = "/examples/" + name
                self.assertIn(('href="https://get.lyot.dev' + path + '"').encode(), page)
                code, heads, data = get(path)
                self.assertEqual(code, 200, path)
                self.assertEqual(heads.get_content_type(), "application/json")
                if name == "build-report.json":
                    self.assertEqual(data, (Path(__file__).resolve().parents[1] / "examples" / name).read_bytes())
                files[name] = json.loads(data)
            failures = files["build-report.json"]["failures"]
            for name, keys in (("build-errors.json", ["job", "error"]),
                               ("build-runs.json", ["job", "error", "run"])):
                self.assertEqual(files[name], {"columns": keys,
                                 "rows": [[row[k] for k in keys] for row in failures]})

    def test_separation(self):
        with origin(PUBLIC) as get:
            for path in ("/app.js", "/team", "/console", "/dashboard", "/index.html",
                         "/site/interest.template", "/api/interest", "/api/identity",
                         "/api/trend", "/api/state", "/api/review", "/404", "/.env"):
                status, heads, data = get(path)
                self.assertEqual(status, 404, path)
                self.assertIn("noindex", heads["X-Robots-Tag"])
                self.assertNotIn(b"Access token", data)
            for path in ("/", "/api/interest", "/healthz", "/api/state"):
                self.assertEqual(get(path, method="POST")[0], 405)
            for host in (STAGING, "attacker.invalid", "lyot.dev.attacker.invalid"):
                self.assertEqual(get("/", host)[0], 421)
            code, heads, _ = get("/agents?from=demo", "www.lyot.dev")
            self.assertEqual(code, 308)
            self.assertEqual(heads["Location"], "https://lyot.dev/agents?from=demo")

    def test_staging_loopback_and_health(self):
        digest = hashlib.sha256(BINARY.read_bytes()).hexdigest()
        with origin(STAGING) as get:
            for host in (STAGING, None):
                self.assertIn(b"Disallow: /", get("/robots.txt",host)[2])
                self.assertIn("noindex",get("/",host)[1]["X-Robots-Tag"])
                code, heads, data = get("/healthz",host)
                self.assertEqual(code,200)
                self.assertIn("no-store",heads["Cache-Control"])
                self.assertEqual(json.loads(data), {"status":"ok","binary_sha256":digest})
            self.assertEqual(get("/", PUBLIC)[0], 421)
            self.assertEqual(get("/", "www.lyot.dev")[0], 421)

    def test_refuse_unexpected_origin_or_public_bind(self):
        for flag, value in (("--listen","0.0.0.0:0"), ("--public-url","http://lyot.dev")):
            cmd = [BINARY]
            if flag == "--listen":
                cmd += ["--public-url","https://lyot.dev"]
            result = subprocess.run([*cmd, flag, value], capture_output=True, timeout=4)
            self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
