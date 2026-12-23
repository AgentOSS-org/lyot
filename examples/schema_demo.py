"""Exercise a known upstream rename with disposable data and the client alone."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


def demo(binary):
    client = shutil.which(binary)
    if not client:
        raise SystemExit("Supply a local Lyot executable.")
    source = "ci.release"
    report = Path(__file__).with_name("build-report.json").read_bytes()
    # The hypothetical API change is known in this synthetic test.
    revised = report.replace(b'"error":', b'"message":')
    if report == revised:
        raise SystemExit("The synthetic report has changed.")
    with tempfile.TemporaryDirectory(prefix="lyot-drift-") as root:
        env = {"HOME": root, "LYOT_HOME": str(Path(root) / "state")}

        def run(*args, data=b"", status=0):
            result = subprocess.run([client, "--json", *args], env=env, input=data,
                                    capture_output=True, timeout=30)
            if result.returncode != status or (status and result.stdout):
                raise SystemExit(f"Unexpected result for {args[0]} ({result.returncode})")
            return json.loads(result.stderr if status else result.stdout)

        label = ["--agent", "triage", "--reason"]
        run("profile", "update", source, "--rows", "/failures", "--format", "table",
            "--keep", "job,error", *label, "Summarize all failed jobs")
        base = run("schema", "learn", source, *label, "Protect the release summary", data=report)
        output = run(source, data=report)["output"]
        print(f"Trusted sample   {output['input_tokens']:,} → {output['output_tokens']} tokens")
        print(output["text"])
        err = run(source, data=revised, status=2)["error"]
        if err["code"] != "E_DRIFT":
            raise SystemExit("Expected schema drift.")
        print("Changed input    E_DRIFT, no filtered output")
        diff = run("schema", "diff", source, data=revised)
        for change in diff["drift"]["changes"]:
            print(f"  {change['kind']:<10} {change['path']}")
        proposal = diff["rename_candidate"]
        if not proposal or (proposal["from"], proposal["to"]) != ("error", "message"):
            raise SystemExit("Unexpected rename candidate.")
        mapping = ["schema", "repair", source, "--from", "error", "--to", "message"]
        preview = run(*mapping, data=revised)
        print(f"Preview          {preview['sample']['output']} tokens, profile unchanged")
        applied = run(*mapping, "--apply", "--guard", str(preview["guard"]),
                      "--expected", str(preview["profile_version"]), *label,
                      "The test producer renamed error to message", data=revised)
        if run(source, data=revised)["output"]["text"] != output["text"]:
            raise SystemExit("The repaired result changed.")
        print("Applied          Identical result with the original error column")
        run("schema", "rollback", source, "--to", str(base["guard"]),
            "--guard", str(applied["guard"]), "--expected", str(applied["profile_version"]),
            *label, "Restore the original producer contract")
        if run(source, data=report)["output"]["text"] != output["text"]:
            raise SystemExit("The restored result changed.")
        print("Rolled back      Original profile and schema both work again")
    print("Temporary workspace removed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", default="lyot", help="Path to the client")
    demo(parser.parse_args().binary)
