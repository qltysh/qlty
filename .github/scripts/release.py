#!/usr/bin/env python3
"""Decide, number and describe a Qlty CLI release.

plan       Print the version to release for a push to main, or nothing.
notes      Print the release notes for a version.
changelog  Print CHANGELOG.md with a heading for every release.

Each pull request that changes CLI behavior adds a bullet under `## Changes` in CHANGELOG.md, and nothing removes
them, so the entries of a release are the bullets that section gained since the tag before it.
"""

import argparse
import json
import os
import subprocess
import sys

RELEASE_LABEL = "release"
CHANGES_HEADING = "## Changes"
NO_CHANGES = "No user-facing changes"


class Git:
    def __init__(self, cwd=None):
        self.cwd = cwd

    def run(self, *args, check=True):
        result = subprocess.run(
            ["git", *args], cwd=self.cwd, capture_output=True, text=True
        )
        if check and result.returncode != 0:
            raise RuntimeError(f"git {' '.join(args)} failed: {result.stderr.strip()}")
        return result

    def release_tags(self):
        """Every vX.Y.Z tag, highest version first."""
        tags = self.run("tag", "--list", "v*").stdout.split()
        versions = sorted((parse_version(tag[1:]), tag) for tag in tags if parse_version(tag[1:]))
        return [tag for _version, tag in reversed(versions)]

    def first_parent_commits(self, since, until):
        return self.run("rev-list", "--first-parent", f"{since}..{until}").stdout.split()

    def changelog_at(self, ref):
        result = self.run("show", f"{ref}:CHANGELOG.md", check=False)
        return result.stdout if result.returncode == 0 else ""

    def commit_date(self, ref):
        return self.run("log", "-1", "--format=%cs", ref).stdout.strip()


class GitHub:
    """Pull requests and their label events, through the gh CLI."""

    def __init__(self, repository, pulls=None, events=None):
        self.repository = repository
        self._pulls = pulls
        self._events = events

    @classmethod
    def create(cls, repository):
        return cls(repository)

    @classmethod
    def create_null(cls, pulls=None, events=None):
        return cls("owner/repo", pulls=pulls or {}, events=events or {})

    def merged_pull_request(self, sha):
        if self._pulls is not None:
            return self._pulls.get(sha)

        pulls = self._api(f"repos/{self.repository}/commits/{sha}/pulls")
        for pull in pulls:
            if pull.get("merge_commit_sha") == sha and pull.get("merged_at"):
                return pull
        return None

    def issue_events(self, number):
        if self._events is not None:
            return self._events.get(number, [])

        pages = self._api(f"repos/{self.repository}/issues/{number}/events", paginate=True)
        return [event for page in pages for event in page]

    def _api(self, path, paginate=False):
        args = ["gh", "api", path]
        if paginate:
            args += ["--paginate", "--slurp"]
        result = subprocess.run(args, capture_output=True, text=True, check=True)
        return json.loads(result.stdout)


def parse_version(text):
    """(major, minor, patch) for an X.Y.Z version, or None for anything else."""
    parts = text.split(".")
    if len(parts) != 3 or not all(part.isdigit() for part in parts):
        return None
    return tuple(int(part) for part in parts)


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
    not only the one at sha: a release run that failed or that a newer push replaced in the queue is picked up by
    the next push.
    """
    last_tag = git.release_tags()[0]
    for commit in git.first_parent_commits(last_tag, sha):
        pull = github.merged_pull_request(commit)
        if pull and labeled_at_merge(github.issue_events(pull["number"]), pull["merged_at"]):
            version = next_version(git)
            print(f"#{pull['number']} merged with the {RELEASE_LABEL} label after {last_tag}: v{version}", file=log)
            return version

    print(f"No pull request merged since {last_tag} had the {RELEASE_LABEL} label", file=log)
    return None


def changes(changelog):
    """The bullets under the changes heading, or None when there is no such heading."""
    bullets = None
    current = None

    for line in changelog.splitlines():
        if line.rstrip() == CHANGES_HEADING:
            bullets = []
            continue
        if bullets is None:
            continue
        if line.startswith("## "):
            break

        if line.startswith(("- ", "* ")):
            current = [line.rstrip()]
            bullets.append(current)
        elif current is not None and line.startswith((" ", "\t")) and line.strip():
            current.append(line.rstrip())
        else:
            current = None

    return None if bullets is None else ["\n".join(bullet) for bullet in bullets]


def release_sections(git, version, date, ref="HEAD"):
    """(version, date, bullets) for this release and every earlier one made from the changes section, newest first."""
    sections = []
    bullets = changes(git.changelog_at(ref)) or []

    for tag in [tag for tag in git.release_tags() if parse_version(tag[1:]) < parse_version(version)]:
        tag_bullets = changes(git.changelog_at(tag))
        released = set(tag_bullets or [])
        sections.append((version, date, [bullet for bullet in bullets if bullet not in released]))
        if tag_bullets is None:
            return sections
        bullets, version, date = tag_bullets, tag[1:], git.commit_date(tag)

    sections.append((version, date, bullets))
    return sections


def notes(git, version, ref="HEAD"):
    _version, _date, bullets = release_sections(git, version, None, ref)[0]
    return "\n".join(bullets) if bullets else NO_CHANGES


def changelog(git, version, date, ref="HEAD"):
    lines = git.changelog_at(ref).splitlines()
    start = lines.index(CHANGES_HEADING)
    end = next((i for i in range(start + 1, len(lines)) if lines[i].startswith("## ")), len(lines))

    rendered = []
    for section_version, section_date, bullets in release_sections(git, version, date, ref):
        rendered += [f"## v{section_version} ({section_date})", ""]
        rendered += bullets or [NO_CHANGES]
        rendered.append("")

    return "\n".join(lines[:start] + rendered + lines[end:]) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)

    plan_parser = commands.add_parser("plan")
    plan_parser.add_argument("--sha", required=True)

    notes_parser = commands.add_parser("notes")
    notes_parser.add_argument("--version", required=True)

    changelog_parser = commands.add_parser("changelog")
    changelog_parser.add_argument("--version", required=True)
    changelog_parser.add_argument("--date", required=True)

    args = parser.parse_args(argv)
    git = Git()

    if args.command == "plan":
        print(plan(git, GitHub.create(os.environ["GITHUB_REPOSITORY"]), args.sha) or "")
    elif args.command == "notes":
        print(notes(git, args.version))
    else:
        sys.stdout.write(changelog(git, args.version, args.date))


if __name__ == "__main__":
    main()
