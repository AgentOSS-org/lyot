"""Run a single synthetic pull and recover the missing IDs without a second pull."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def practice(executable):
    with tempfile.TemporaryDirectory(prefix="lyot-practice-") as folder:
        root = Path(folder)
        env = dict(PATH=os.environ["PATH"], HOME=str(root), LYOT_HOME=str(root / "state"), LYOT_WORKSPACE="practice")

        def call(*args):
            # Only pass the rendered text or the specific field on to the agent.
            data = subprocess.check_output([executable, "--json", *args], env=env)
            return json.loads(data)

        # Simulate an upstream tool with a side effect. The marker counts executions.
        producer = root / "inbox"
        producer.write_text('#!/bin/sh\nprintf "pulled\\n" >> "$1"\ncat "$2"\n')
        producer.chmod(0o700)
        marker = root / "pulls"
        sample = Path(__file__).with_name("inbox.json").resolve()
        saved = call("run", "--cache-hours", "1", "--", producer, marker, sample)
        run = saved["entry"]["id"]
        source = saved["source"]
        print("Initial view")
        print(saved["output"]["text"])
        first_id = call("show", run, "--field", "/conversations/0/messages/0/id")
        print(f"\nFirst message ID is {first_id}. Adding IDs to {source}.")
        call("add", source, "id", "--agent", "inbox", "--reason", "Reply to a specific message")
        revised = call("replay", run)["output"]
        print(revised["text"])
        call("undo", source, "--agent", "inbox", "--reason", "Return to reading summaries")
        restored = call("replay", run)["output"]
        call("delete", run)
        if (first_id != 1 or "#1 @build" not in revised["text"]
                or restored != saved["output"] or marker.read_text() != "pulled\n"):
            raise RuntimeError("The expected one-pull replay did not occur.")
        print("\nOne pull. Original view restored. Sample deleted.")


if __name__ == "__main__":
    practice(sys.argv[1] if len(sys.argv) > 1 else "lyot")
