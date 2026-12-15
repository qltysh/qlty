// Release notes and the released CHANGELOG.md, from the changes section.
//
// Each pull request that changes CLI behavior adds a bullet under `## Changes` in CHANGELOG.md, and nothing removes
// them, so the entries of a release are the bullets that section gained since the tag before it.

const CHANGES_HEADING = "## Changes";
const NOTICE_PREFIX = "## Notice: ";
const NO_CHANGES = "No user-facing changes";

type Version = [major: number, minor: number, patch: number];

export interface History {
  releaseTags(): string[];
  changelogAt(ref: string): string;
  commitDate(ref: string): string;
}

interface Section {
  version: string;
  date: string | null;
  bullets: string[];
}

export class ChangelogError extends Error {}

export function parseVersion(text: string): Version | null {
  const parts = text.split(".");
  if (parts.length !== 3 || !parts.every((part) => /^[0-9]+$/.test(part))) {
    return null;
  }
  const [major, minor, patch] = parts.map(Number);
  return [major, minor, patch];
}

export function compareVersions(a: Version, b: Version): number {
  return a[0] - b[0] || a[1] - b[1] || a[2] - b[2];
}

export function tagVersion(tag: string): Version {
  const version = parseVersion(tag.slice(1));
  if (!tag.startsWith("v") || !version) {
    throw new Error(`${tag} is not a vX.Y.Z tag`);
  }
  return version;
}

// A trailing newline ends the last line rather than starting an empty one.
function splitLines(text: string): string[] {
  const lines = text.split(/\r?\n/);
  if (lines.at(-1) === "") {
    lines.pop();
  }
  return lines;
}

function isReleaseHeading(line: string): boolean {
  const [hashes, tag] = line.split(/\s+/);
  return (
    hashes === "##" &&
    tag !== undefined &&
    tag.startsWith("v") &&
    parseVersion(tag.slice(1)) !== null
  );
}

/** Throw a ChangelogError unless the changes section comes first, followed only by notices until the releases. */
export function check(changelog: string): void {
  const headings = splitLines(changelog)
    .filter((line) => line.startsWith("## "))
    .map((line) => line.trimEnd());
  if (headings[0] !== CHANGES_HEADING) {
    const found =
      headings.length > 0 ? JSON.stringify(headings[0]) : "no section";
    throw new ChangelogError(
      `CHANGELOG.md must start with a ${JSON.stringify(CHANGES_HEADING)} section, but starts with ${found}`,
    );
  }

  for (const heading of headings.slice(1)) {
    if (isReleaseHeading(heading)) {
      return;
    }
    if (!heading.startsWith(NOTICE_PREFIX)) {
      throw new ChangelogError(
        `${JSON.stringify(heading)} comes before the releases in CHANGELOG.md, so a release would leave its ` +
          `bullets out. Move them under ${JSON.stringify(CHANGES_HEADING)} and remove the heading.`,
      );
    }
  }
}

/** Where the changes section's lines start and end, or null when there is no such section. */
function changesSection(
  lines: string[],
): { start: number; end: number } | null {
  const heading = lines.findIndex((line) => line.trimEnd() === CHANGES_HEADING);
  if (heading === -1) {
    return null;
  }
  const next = lines.findIndex(
    (line, i) => i > heading && line.startsWith("## "),
  );
  return { start: heading + 1, end: next === -1 ? lines.length : next };
}

function continuesBullet(line: string): boolean {
  return (line.startsWith(" ") || line.startsWith("\t")) && line.trim() !== "";
}

/** The bullets under the changes heading, or null when there is no such heading. */
export function changes(changelog: string): string[] | null {
  const lines = splitLines(changelog);
  const section = changesSection(lines);
  if (section === null) {
    return null;
  }

  const bullets: string[][] = [];
  let current: string[] | null = null;
  for (const line of lines.slice(section.start, section.end)) {
    if (line.startsWith("- ") || line.startsWith("* ")) {
      current = [line.trimEnd()];
      bullets.push(current);
    } else if (current !== null && continuesBullet(line)) {
      current.push(line.trimEnd());
    } else {
      current = null;
    }
  }
  return bullets.map((bullet) => bullet.join("\n"));
}

/** This release and every earlier one made from the changes section, newest first. */
function releaseSections(
  history: History,
  version: string,
  date: string | null,
  ref: string,
): Section[] {
  const current = history.changelogAt(ref);
  check(current);
  const target = tagVersion(`v${version}`);
  const earlierTags = history
    .releaseTags()
    .filter((tag) => compareVersions(tagVersion(tag), target) < 0);

  const sections: Section[] = [];
  let section: Section = { version, date, bullets: changes(current) ?? [] };
  for (const tag of earlierTags) {
    const tagBullets = changes(history.changelogAt(tag));
    const released = new Set(tagBullets ?? []);
    sections.push({
      ...section,
      bullets: section.bullets.filter((bullet) => !released.has(bullet)),
    });
    if (tagBullets === null) {
      return sections;
    }
    section = {
      version: tag.slice(1),
      date: history.commitDate(tag),
      bullets: tagBullets,
    };
  }

  sections.push(section);
  return sections;
}

/** Each notice section, from its heading to the next section, without the blank lines that end it. */
function notices(changelog: string): string[] {
  const sections: string[][] = [];
  let current: string[] | null = null;
  for (const line of splitLines(changelog)) {
    if (line.startsWith("## ")) {
      current = line.startsWith(NOTICE_PREFIX) ? [] : null;
      if (current !== null) {
        sections.push(current);
      }
    }
    current?.push(line.trimEnd());
  }
  return sections.map((lines) => lines.join("\n").trimEnd());
}

/** The bullets added since the release before version, then the notices added since then. */
export function notes(history: History, version: string, ref = "HEAD"): string {
  const [{ bullets }] = releaseSections(history, version, null, ref);
  const target = tagVersion(`v${version}`);
  const [previous] = history
    .releaseTags()
    .filter((tag) => compareVersions(tagVersion(tag), target) < 0);
  const released = new Set(
    previous === undefined ? [] : notices(history.changelogAt(previous)),
  );
  const added = notices(history.changelogAt(ref)).filter(
    (notice) => !released.has(notice),
  );
  return [bullets.length > 0 ? bullets.join("\n") : NO_CHANGES, ...added].join(
    "\n\n",
  );
}

/** CHANGELOG.md at ref, released as version on the day of ref's commit. */
export function changelog(
  history: History,
  version: string,
  ref = "HEAD",
): string {
  const lines = splitLines(history.changelogAt(ref));
  const sections = releaseSections(
    history,
    version,
    history.commitDate(ref),
    ref,
  );
  const section = changesSection(lines);
  if (section === null) {
    throw new ChangelogError(
      `CHANGELOG.md has no ${JSON.stringify(CHANGES_HEADING)} section`,
    );
  }

  const rendered = sections.flatMap((section) => [
    `## v${section.version} (${section.date})`,
    "",
    ...(section.bullets.length > 0 ? section.bullets : [NO_CHANGES]),
    "",
  ]);

  return (
    [
      ...lines.slice(0, section.start - 1),
      ...rendered,
      ...lines.slice(section.end),
    ].join("\n") + "\n"
  );
}
