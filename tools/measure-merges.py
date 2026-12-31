"""How long a change takes from the prompt to `main`, for the last merged pull requests.

    python3 tools/measure-merges.py [--last 30] [--days 7] [--json FILE]

    work    from the last prompt of a person, or the pull request before it in the same session, until this one was opened.
            Only for sessions of Claude Code on this computer. Without one it says from the first commit, with a `~`
    checks  until the checks passed for the last time
    queue   from then until the merge
    failed  rounds of checks that failed, in the pull request and in the queue

It asks GitHub with `gh` and changes nothing.
"""
import argparse
import datetime
import glob
import json
import os
import re
import statistics
import subprocess

# What tools and other agents write into a session.
NOT_A_PROMPT = re.compile(
    r"<|\[SYSTEM|\[Request interrupted|Caveat:|This session is being continued"
    r"|\[T3 Code: |Delegated task \"|(Update on p|P)ull request #\d+ \("
)


def when(text):
    return datetime.datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()


def gh(*words):
    return json.loads(subprocess.run(["gh", *words], capture_output=True, text=True, check=True).stdout)


def prompt(entry):
    """Whether a person wrote this line of a session."""
    content = (entry.get("message") or {}).get("content")
    if entry.get("type") != "user" or entry.get("isMeta") or entry.get("isSidechain"):
        return False
    if isinstance(content, list):
        if any(part.get("type") == "tool_result" for part in content if isinstance(part, dict)):
            return False
        content = " ".join(part.get("text", "") for part in content if isinstance(part, dict))
    content = re.sub(r"<system-reminder>.*?</system-reminder>", "", content or "", flags=re.S).strip()
    return bool(content) and not NOT_A_PROMPT.match(content)


def sessions(opened, days, folder="~/.claude/projects"):
    """For each pull request in `opened`, a number with its time and address, when the work on it began."""
    began = {}
    oldest = datetime.datetime.now().timestamp() - days * 86400
    for path in glob.glob(os.path.expanduser(f"{folder}/**/*.jsonl"), recursive=True):
        if os.path.getmtime(path) < oldest:
            continue
        start = None
        with open(path, errors="ignore") as lines:
            for line in lines:
                made = "tool_result" in line and "/pull/" in line
                if not made and '"type":"user"' not in line:
                    continue
                try:
                    entry = json.loads(line)
                    now = when(entry["timestamp"])
                except (ValueError, KeyError):
                    continue
                # An agent that was started by another one has its prompt in the first message.
                if start is None or prompt(entry):
                    start = now
                for number, (time, address) in opened.items() if made else ():
                    # The answer to the command that opened it, not to one that looked at it later.
                    if -5 <= now - time <= 120 and re.search(re.escape(address) + r"\b", line) and start:
                        began[number] = min(start, began.get(number, start))
                        start = now
    return began


def middle(values):
    values = [value for value in values if value is not None]
    if len(values) < 2:
        return "-"
    low, half, high = statistics.quantiles(values, n=4)
    return f"{half:.0f} ({low:.0f} to {high:.0f})"


def main():
    asked = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    asked.add_argument("--last", type=int, default=30, help="how many pull requests")
    asked.add_argument("--days", type=int, default=7, help="how old a session may be")
    asked.add_argument("--json", metavar="FILE", help="also write the numbers there")
    asked = asked.parse_args()
    fields = "number,title,url,createdAt,mergedAt,headRefName"
    pulls = gh("pr", "list", "--state", "merged", "--limit", str(asked.last), "--json", fields)
    if not pulls:
        return print("No pull request was merged")
    fields = "event,conclusion,startedAt,updatedAt,createdAt,headBranch"
    runs = gh("run", "list", "--workflow", "ci.yml", "--limit", str(asked.last * 8), "--json", fields)
    began = sessions({pull["number"]: (when(pull["createdAt"]), pull["url"]) for pull in pulls}, asked.days)
    rows = []
    for pull in pulls:
        opened, merged = when(pull["createdAt"]), when(pull["mergedAt"])
        # A branch can have the name of an older one.
        mine = [
            run
            for run in runs
            if run["event"] == "pull_request" and run["headBranch"] == pull["headRefName"]
            and opened - 60 <= when(run["createdAt"]) <= merged
        ]
        queued = [run for run in runs if run["event"] == "merge_group" and f"/pr-{pull['number']}-" in run["headBranch"]]
        passed = [when(run["updatedAt"]) for run in mine if run["conclusion"] == "success"]
        passed = max((time for time in passed if time <= merged), default=None)
        start, about = began.get(pull["number"]), False
        if start is None:
            path = f"repos/{{owner}}/{{repo}}/pulls/{pull['number']}/commits?per_page=100"
            start, about = min((when(item["commit"]["author"]["date"]) for item in gh("api", path)), default=opened), True
        rows.append(
            {
                "number": pull["number"],
                "title": pull["title"],
                "merged": pull["mergedAt"],
                "work": max(0, opened - start) / 60,
                "about": about,
                "checks": (passed - opened) / 60 if passed else None,
                "queue": (merged - passed) / 60 if passed else None,
                "failed": sum(run["conclusion"] == "failure" for run in mine + queued),
                "all": (merged - min(start, opened)) / 60,
            }
        )
    show = lambda value: "-" if value is None else f"{value:.0f}"
    print(f"{'':>5} {'work':>6} {'checks':>6} {'queue':>6} {'failed':>6} {'all':>6}  minutes")
    for row in rows:
        work = ("~" if row["about"] else "") + show(row["work"])
        numbers = f"{work:>6} {show(row['checks']):>6} {show(row['queue']):>6} {row['failed']:>6} {show(row['all']):>6}"
        print(f"{row['number']:>5} {numbers}  {row['title'][:60]}")
    print("\nThe median, and the middle half:")
    for name in ("work", "checks", "queue", "all"):
        known = [row[name] for row in rows if name not in ("work", "all") or not row["about"]]
        print(f"  {name:<7}{middle(known)}" + ("   with a session only" if name in ("work", "all") else ""))
    print(f"  opened to merged {middle([(row['checks'] or 0) + (row['queue'] or 0) for row in rows if row['checks']])}")
    if asked.json:
        with open(asked.json, "w") as file:
            json.dump(rows, file, indent=1)


if __name__ == "__main__":
    main()
