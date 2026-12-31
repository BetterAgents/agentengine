#!/usr/bin/env python3
"""Put the crates of a commit on crates.io. See docs/Publishing.md.

    python3 tools/publish.py              # Pack and build all of them as crates.io would. Uploads nothing.
    python3 tools/publish.py --upload     # For good: nobody can change or delete a version afterwards.
"""
import argparse
import json
import re
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ENGINE = Path(__file__).resolve().parent.parent
# A path as `include_str!` and the macros around it take it, from the folder of the source.
PATH = re.compile(r'"((?:\.\./)+[^"\s]+)"')
# A new crate may come every ten minutes, after five at once. New versions every minute, after thirty.
PATIENCE = 60


def run(*words, cwd, **more):
    return subprocess.run(words, cwd=cwd, check=True, text=True, **more)


def ask(*words, cwd=ENGINE):
    return run(*words, cwd=cwd, stdout=subprocess.PIPE).stdout


def packages(engine):
    """Those that are published, needs first."""
    listed = json.loads(ask("cargo", "metadata", "--no-deps", "--format-version=1", cwd=engine))["packages"]
    # `publish = false` is an empty list.
    left = {package["name"]: package for package in listed if package["publish"] != []}
    # One without a version is left out of the package. That is how two crates can test each other.
    needs = {name: {need["name"] for need in package["dependencies"] if need["req"] != "*"} & left.keys() - {name}
             for name, package in left.items()}
    order = []
    while left:
        ready = sorted(name for name in left if not needs[name] & left.keys())
        if not ready:
            sys.exit(f"error: these need each other: {', '.join(sorted(left))}\n"
                     "  fix: write one of the `dev-dependencies` as a path without a version")
        order += [left.pop(name) for name in ready]
    return order


def carry(engine, package):
    """A package has only the files of its own folder. Copy what its code includes from elsewhere, and the licences."""
    folder = Path(package["manifest_path"]).parent
    if package["license"] == "MIT OR Apache-2.0":
        for name in ["LICENSE-MIT", "LICENSE-APACHE"]:
            shutil.copy(engine / name, folder / name)
    for source in sorted((folder / "src").rglob("*.rs")):
        def here(found):
            file = (source.parent / found[1]).resolve()
            if file.is_relative_to(folder) or not file.is_file():
                return found[0]
            to = folder / "carried" / "-".join(file.relative_to(engine).parts)
            to.parent.mkdir(exist_ok=True)
            shutil.copy(file, to)
            up = "../" * len(source.parent.relative_to(folder).parts)
            return f'"{up}carried/{to.name}"'

        text = source.read_text(encoding="utf-8")
        new = PATH.sub(here, text)
        if new != text:
            source.write_text(new, encoding="utf-8")


def is_there(name, version):
    """Whether crates.io has it already, so that a second call goes on where the first one ended."""
    request = urllib.request.Request(f"https://index.crates.io/{name[:2]}/{name[2:4]}/{name}")
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            return any(json.loads(line)["vers"] == version for line in answer.read().decode().splitlines())
    except urllib.error.HTTPError as error:
        if error.code in (404, 410, 451):
            return False
        raise


def upload(engine, target, all_of_them):
    for at, package in enumerate(all_of_them, 1):
        name, version = package["name"], package["version"]
        what = f"{at} of {len(all_of_them)}: {name} {version}"
        if is_there(name, version):
            print(f"{what} is there already", flush=True)
            continue
        while True:
            # It was built before the first upload.
            words = ["cargo", "publish", "--no-verify", "--allow-dirty", "--target-dir", str(target), "-p", name]
            done = subprocess.run(words, cwd=engine, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if done.returncode == 0:
                print(f"{what} is published", flush=True)
                break
            if "429" not in done.stdout and "too many" not in done.stdout.lower():
                sys.exit(f"{done.stdout}\nerror: {what} was refused. Call the same again: it goes on from here")
            print(f"{what} waits: crates.io takes no more for now", flush=True)
            time.sleep(PATIENCE)


def main():
    told = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    told.add_argument("--upload", action="store_true", help="publish, after the same checks")
    told.add_argument("--built", action="store_true", help="with --upload: this commit has passed the checks before")
    wanted = told.parse_args()
    commit = ask("git", "rev-parse", "HEAD").strip()
    if ask("git", "status", "--porcelain").strip():
        sys.exit("error: there are changes without a commit\n  fix: a package names its commit, so commit them first")
    if wanted.upload:
        run("git", "fetch", "-q", "origin", "main", cwd=ENGINE)
        if subprocess.run(["git", "merge-base", "--is-ancestor", commit, "origin/main"], cwd=ENGINE).returncode:
            sys.exit("error: this commit is not on main\n  fix: new games fetch it from GitHub, so merge it first")
    # Cargo remembers what it unpacked by this path, and would build an older package with the same version again.
    place = ENGINE / "target" / "publish" / commit[:12]
    engine, target = place / "engine", place / "target"
    shutil.rmtree(place.parent, ignore_errors=True)
    place.mkdir(parents=True)
    run("git", "clone", "-q", "--shared", "--no-checkout", str(ENGINE), str(engine), cwd=place)
    run("git", "checkout", "-q", commit, cwd=engine)
    all_of_them = packages(engine)
    for package in all_of_them:
        carry(engine, package)
    if not (wanted.upload and wanted.built):
        names = [word for package in all_of_them for word in ("-p", package["name"])]
        words = ["cargo", "package", "--allow-dirty", "--target-dir", str(target), *names]
        if subprocess.run(words, cwd=engine).returncode:
            sys.exit("error: not all crates build from their packages")
        print(f"{len(all_of_them)} crates of {commit[:12]} can be published")
    if wanted.upload:
        upload(engine, target, all_of_them)


if __name__ == "__main__":
    main()
