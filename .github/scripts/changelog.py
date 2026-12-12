"""Release notes and the released CHANGELOG.md, from the changes section.

Each pull request that changes CLI behavior adds a bullet under `## Changes` in CHANGELOG.md, and nothing removes
them, so the entries of a release are the bullets that section gained since the tag before it.
"""

CHANGES_HEADING = "## Changes"
NOTICE_PREFIX = "## Notice: "
NO_CHANGES = "No user-facing changes"


class ChangelogError(Exception):
    pass


def parse_version(text):
    """(major, minor, patch) for an X.Y.Z version, or None for anything else."""
    parts = text.split(".")
    if len(parts) != 3 or not all(part.isdigit() for part in parts):
        return None
    return tuple(int(part) for part in parts)


def release_heading(line):
    words = line.split()
    return len(words) > 1 and words[0] == "##" and words[1][:1] == "v" and parse_version(words[1][1:]) is not None


def check(changelog):
    """Raise ChangelogError unless the changes section comes first, followed only by notices until the releases."""
    headings = [line.rstrip() for line in changelog.splitlines() if line.startswith("## ")]
    if not headings or headings[0] != CHANGES_HEADING:
        found = repr(headings[0]) if headings else "no section"
        raise ChangelogError(f"CHANGELOG.md must start with a {CHANGES_HEADING!r} section, but starts with {found}")

    for heading in headings[1:]:
        if release_heading(heading):
            return
        if not heading.startswith(NOTICE_PREFIX):
            raise ChangelogError(
                f"{heading!r} comes before the releases in CHANGELOG.md, so a release would leave its bullets out. "
                f"Move them under {CHANGES_HEADING!r} and remove the heading."
            )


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
    current = git.changelog_at(ref)
    check(current)
    bullets = changes(current)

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


def changelog(git, version, ref="HEAD"):
    """CHANGELOG.md at ref, released as version on the day of ref's commit."""
    lines = git.changelog_at(ref).splitlines()
    sections = release_sections(git, version, git.commit_date(ref), ref)
    start = next(i for i, line in enumerate(lines) if line.rstrip() == CHANGES_HEADING)
    end = next((i for i in range(start + 1, len(lines)) if lines[i].startswith("## ")), len(lines))

    rendered = []
    for section_version, section_date, bullets in sections:
        rendered += [f"## v{section_version} ({section_date})", ""]
        rendered += bullets or [NO_CHANGES]
        rendered.append("")

    return "\n".join(lines[:start] + rendered + lines[end:]) + "\n"
