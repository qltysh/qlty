#!/usr/bin/env python3
"""Decide, number and describe a Qlty CLI release.

plan       Print the version to release for a push to main, or nothing.
notes      Print the release notes for a version.
changelog  Print CHANGELOG.md with a heading for every release.
check      Fail unless CHANGELOG.md starts with the changes section.
"""

import argparse
import json
import os
import subprocess
import sys
import time

from changelog import ChangelogError, changelog, check, notes, parse_version

RELEASE_LABEL = "release"
PULL_REQUEST_ATTEMPTS = 5
PULL_REQUEST_RETRY_SECONDS = 5


class Git:
    def __init__(self, cwd=None):
        self.cwd = cwd

    def run(self, *args, check=True):
        result = subprocess.run(
            ["git", *args], cwd=self.cwd, capture_output=True, text=True, env={**os.environ, "TZ": "UTC"}
        )
        if check and result.returncode != 0:
            raise RuntimeError(f"git {' '.join(args)} failed: {result.stderr.strip()}")
        return result

    def release_tags(self, at=None):
        """Every vX.Y.Z tag, or every one at a commit, highest version first."""
        points_at = ["--points-at", at] if at else []
        tags = self.run("tag", "--list", *points_at, "v*").stdout.split()
        versions = sorted((parse_version(tag[1:]), tag) for tag in tags if parse_version(tag[1:]))
        return [tag for _version, tag in reversed(versions)]

    def first_parent_commits(self, since, until):
        return self.run("rev-list", "--first-parent", f"{since}..{until}").stdout.split()

    def changelog_at(self, ref):
        result = self.run("show", f"{ref}:CHANGELOG.md", check=False)
        return result.stdout if result.returncode == 0 else ""

    def commit_date(self, ref):
        return self.run("log", "-1", "--format=%cd", "--date=format-local:%Y-%m-%d", ref).stdout.strip()


class GitHub:
    """Pull requests and their label events, through the gh CLI."""

    def __init__(self, repository, api, sleep):
        self.repository = repository
        self._api = api
        self._sleep = sleep

    @classmethod
    def create(cls, repository):
        return cls(repository, api=_gh_api, sleep=time.sleep)

    @classmethod
    def create_null(cls, responses=None):
        """responses maps an API path to the bodies gh prints for it, one per call, repeating the last."""
        return cls("owner/repo", api=_NullApi(responses or {}), sleep=lambda _seconds: None)

    def merged_pull_request(self, sha, attempts=1):
        """The pull request whose merge made sha. GitHub can take a few seconds to link a new merge to it."""
        for attempt in range(attempts):
            if attempt:
                self._sleep(PULL_REQUEST_RETRY_SECONDS)
            for pull in self._api(f"repos/{self.repository}/commits/{sha}/pulls"):
                if pull.get("merge_commit_sha") == sha and pull.get("merged_at"):
                    return pull
        return None

    def issue_events(self, number):
        pages = self._api(f"repos/{self.repository}/issues/{number}/events", paginate=True)
        return [event for page in pages for event in page]


def _gh_api(path, paginate=False):
    args = ["gh", "api", path]
    if paginate:
        args += ["--paginate", "--slurp"]
    return json.loads(subprocess.run(args, stdout=subprocess.PIPE, text=True, check=True).stdout)


class _NullApi:
    def __init__(self, responses):
        self._responses = {path: list(bodies) for path, bodies in responses.items()}

    def __call__(self, path, paginate=False):
        bodies = self._responses.get(path, [[]])
        return bodies.pop(0) if len(bodies) > 1 else bodies[0]


def next_version(git):
    tags = git.release_tags()
    if not tags:
        raise RuntimeError("No vX.Y.Z tag to release after")
    major, minor, _patch = parse_version(tags[0][1:])
    return f"{major}.{minor + 1}.0"


def labeled_at_merge(events, merged_at, label=RELEASE_LABEL):
    """Whether the label was on the pull request when it merged."""
    labeled = False
    for event in sorted(events, key=lambda e: e.get("created_at", "")):
        if (
            event.get("event") in ("labeled", "unlabeled")
            and (event.get("label") or {}).get("name") == label
            and event.get("created_at", "") <= merged_at
        ):
            labeled = event["event"] == "labeled"
    return labeled


def plan(git, github, sha, log=sys.stderr):
    """The version to release at sha, or None.

    Any pull request merged since the last release that had the release label when it merged starts a release,
    not only the one at sha, so a newer push picks up a labeled merge whose run it replaced in the queue. When a
    release's tag is already at sha, a run that tagged it is running again, so it finishes that release.
    """
    tagged = git.release_tags(at=sha)
    if tagged:
        print(f"{tagged[0]} is at {sha}, so this run finishes that release", file=log)
        return tagged[0][1:]

    last_tag = git.release_tags()[0]
    commits = git.first_parent_commits(last_tag, sha)
    for commit in commits:
        attempts = PULL_REQUEST_ATTEMPTS if commit == commits[0] else 1
        pull = github.merged_pull_request(commit, attempts=attempts)
        if pull and labeled_at_merge(github.issue_events(pull["number"]), pull["merged_at"]):
            version = next_version(git)
            print(f"#{pull['number']} merged with the {RELEASE_LABEL} label after {last_tag}: v{version}", file=log)
            return version

    print(f"No pull request merged since {last_tag} had the {RELEASE_LABEL} label", file=log)
    return None


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)

    plan_parser = commands.add_parser("plan")
    plan_parser.add_argument("--sha", required=True)

    notes_parser = commands.add_parser("notes")
    notes_parser.add_argument("--version", required=True)

    changelog_parser = commands.add_parser("changelog")
    changelog_parser.add_argument("--version", required=True)

    commands.add_parser("check")

    args = parser.parse_args(argv)
    git = Git()

    try:
        if args.command == "plan":
            print(plan(git, GitHub.create(os.environ["GITHUB_REPOSITORY"]), args.sha) or "")
        elif args.command == "notes":
            print(notes(git, args.version))
        elif args.command == "changelog":
            sys.stdout.write(changelog(git, args.version))
        else:
            with open("CHANGELOG.md") as file:
                check(file.read())
    except ChangelogError as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main()
