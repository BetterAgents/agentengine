"""Refuse a command that only waits. Claude Code asks this before each command, see .claude/settings.json.

An agent that sleeps until a build is done wakes too late or too early. Its tool wakes it in time if the command itself
runs in the background. `python3 tools/no-long-sleep.py --test` tests it.
"""
import json
import re
import sys

LONGEST = 20
ADVICE = (
    "This command waits for something else. Run the slow command itself in the background and end your turn or do other "
    "work: your tool wakes you when it ends. For a pull request run `gh pr merge` and let your tool watch it. If you must "
    f"poll something outside, do that in the background. Up to {LONGEST - 1} seconds of sleep are fine. See AGENTS.md."
)
HERE_DOCUMENT = re.compile(r"<<-?\s*(['\"]?)(\w+)\1.*?\n\s*\2(?=\n|$)", re.S)
START = r"(?:^|[;&|(\n]|\bdo\b|\bthen\b)\s*"
SLEEP = re.compile(START + r"sleep\s+(\d+(?:\.\d+)?)([smh]?)")
LOOP = re.compile(START + r"(?:until|while)\b.*?\bdo\b.*?\bsleep\s.*?\bdone\b", re.S)


def waits(command):
    command = HERE_DOCUMENT.sub("", command)
    unit = {"": 1, "s": 1, "m": 60, "h": 3600}
    return bool(LOOP.search(command)) or any(float(n) * unit[u] >= LONGEST for n, u in SLEEP.findall(command))


def test():
    for command in ["sleep 100; cat log", "cd x && sleep 1m", "until grep -q done log; do sleep 5; done", "a\nsleep 20"]:
        assert waits(command), command
    for command in ["sleep 2; curl localhost", "cat > a.sh <<'E'\nsleep 600\nE\nsh a.sh", "grep 'sleep 60' x", "ls"]:
        assert not waits(command), command


def main():
    call = json.load(sys.stdin)
    asked = call.get("tool_input", {})
    if not asked.get("run_in_background") and waits(asked.get("command", "")):
        answer = {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": ADVICE}
        print(json.dumps({"hookSpecificOutput": answer}))


if __name__ == "__main__":
    test() if sys.argv[1:] == ["--test"] else main()
