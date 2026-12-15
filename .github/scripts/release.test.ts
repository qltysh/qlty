import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, test } from "node:test";
import {
  ChangelogError,
  changelog,
  changes,
  check,
  notes,
} from "./changelog.ts";
import {
  Git,
  GitHub,
  type IssueEvent,
  labelAtMerge,
  NotFoundError,
  nextVersion,
  plan,
  planManual,
} from "./release.ts";

const OLD_RELEASES = `## v0.680.0 (2026-12-09)

### Fixed

- Update \`zip\` (#3092)
`;

const CHANGES = "## Changes";

const access = (role: string, maintain: boolean) => ({
  role_name: role,
  user: { permissions: { maintain } },
});

const NOTICE = "## Notice: Reinstall PHP\n\nRun `qlty install php` again.";

function changelogText(...bullets: string[]): string {
  return ["# Changelog", "", CHANGES, "", ...bullets, "", OLD_RELEASES].join(
    "\n",
  );
}

class Repository {
  readonly directory = mkdtempSync(join(tmpdir(), "release-test-"));
  readonly git = new Git(this.directory);

  constructor() {
    this.git.run(["init", "--quiet", "--initial-branch=main"]);
    this.git.run(["config", "user.email", "test@example.com"]);
    this.git.run(["config", "user.name", "Test"]);
    this.git.run(["config", "commit.gpgsign", "false"]);
    this.git.run(["config", "tag.gpgsign", "false"]);
    this.git.run(["config", "core.hooksPath", "/dev/null"]);
  }

  commit(text: string, date = "2026-12-10T12:00:00Z"): string {
    writeFileSync(join(this.directory, "CHANGELOG.md"), text);
    this.git.run(["add", "CHANGELOG.md"]);
    execFileSync(
      "git",
      ["commit", "--quiet", "--allow-empty", "-m", "change"],
      {
        cwd: this.directory,
        env: {
          ...process.env,
          GIT_COMMITTER_DATE: date,
          GIT_AUTHOR_DATE: date,
        },
      },
    );
    return this.git.run(["rev-parse", "HEAD"]).stdout.trim();
  }

  tag(name: string, ref = "HEAD"): void {
    this.git.run(["tag", name, ref]);
  }

  release(tag: string, text: string, date?: string): string {
    const sha = this.commit(text, date);
    this.tag(tag, sha);
    return sha;
  }

  close(): void {
    rmSync(this.directory, { recursive: true, force: true });
  }
}

describe("changes", () => {
  test("bullets", () => {
    const text = changelogText(
      "- Fix `qlty check` (#2)",
      "- Add `qlty fmt --all` (#1)",
    );
    assert.deepEqual(changes(text), [
      "- Fix `qlty check` (#2)",
      "- Add `qlty fmt --all` (#1)",
    ]);
  });

  test("wrapped bullet", () => {
    const text = changelogText("- Fix `qlty check`", "  on Windows (#2)");
    assert.deepEqual(changes(text), ["- Fix `qlty check`\n  on Windows (#2)"]);
  });

  test("subheadings are ignored", () => {
    const text = changelogText("### Fixed", "", "- Fix `qlty check` (#2)");
    assert.deepEqual(changes(text), ["- Fix `qlty check` (#2)"]);
  });

  test("empty", () => {
    assert.deepEqual(changes(changelogText()), []);
  });

  test("no heading", () => {
    assert.equal(changes(`# Changelog\n\n${OLD_RELEASES}`), null);
  });
});

describe("check", () => {
  test("changes first", () => {
    assert.doesNotThrow(() => check(changelogText("- Fix (#2)")));
  });

  test("notice before the releases", () => {
    assert.doesNotThrow(() =>
      check(
        changelogText(
          "- Fix (#2)",
          "",
          "## Notice: Plugins reinstall once",
          "",
          "Text",
        ),
      ),
    );
  });

  test("trailing whitespace", () => {
    assert.doesNotThrow(() =>
      check(changelogText("- Fix (#2)").replace(CHANGES, `${CHANGES}  `)),
    );
  });

  test("another section before the releases", () => {
    const text = changelogText(
      "- Fix (#2)",
      "",
      "## Unreleased",
      "",
      "- Add (#3)",
    );
    assert.throws(
      () => check(text),
      /"## Unreleased" comes before the releases/,
    );
  });

  test("another section first", () => {
    const text = changelogText("- Fix (#2)").replace(
      CHANGES,
      `## Unreleased\n\n- Add (#3)\n\n${CHANGES}`,
    );
    assert.throws(
      () => check(text),
      /must start with a "## Changes" section, but starts with "## Unreleased"/,
    );
  });

  test("no changes section", () => {
    assert.throws(
      () => check(`# Changelog\n\n${OLD_RELEASES}`),
      ChangelogError,
    );
  });
});

describe("labelAtMerge", () => {
  const event = (
    kind: string,
    name: string,
    createdAt: string,
    login = "maintainer",
  ): IssueEvent => ({
    event: kind,
    label: { name },
    actor: { login },
    created_at: createdAt,
  });

  test("labeled before merge", () => {
    const events = [event("labeled", "release", "2026-12-10T10:00:00Z")];
    assert.equal(labelAtMerge(events, "2026-12-10T11:00:00Z"), events[0]);
  });

  test("labeled after merge", () => {
    const events = [event("labeled", "release", "2026-12-10T12:00:00Z")];
    assert.equal(labelAtMerge(events, "2026-12-10T11:00:00Z"), null);
  });

  test("unlabeled before merge", () => {
    const events = [
      event("labeled", "release", "2026-12-10T09:00:00Z"),
      event("unlabeled", "release", "2026-12-10T10:00:00Z"),
    ];
    assert.equal(labelAtMerge(events, "2026-12-10T11:00:00Z"), null);
  });

  test("unlabeled after merge", () => {
    const events = [
      event("unlabeled", "release", "2026-12-10T12:00:00Z"),
      event("labeled", "release", "2026-12-10T09:00:00Z"),
    ];
    assert.equal(labelAtMerge(events, "2026-12-10T11:00:00Z"), events[1]);
  });

  test("labeled again by someone else", () => {
    const events = [
      event("labeled", "release", "2026-12-10T08:00:00Z", "writer"),
      event("unlabeled", "release", "2026-12-10T09:00:00Z", "maintainer"),
      event("labeled", "release", "2026-12-10T10:00:00Z", "maintainer"),
    ];
    assert.equal(labelAtMerge(events, "2026-12-10T11:00:00Z"), events[2]);
  });

  test("other label", () => {
    const events = [event("labeled", "bug", "2026-12-10T10:00:00Z")];
    assert.equal(labelAtMerge(events, "2026-12-10T11:00:00Z"), null);
  });
});

describe("with a repository", () => {
  let repository: Repository;

  beforeEach(() => {
    repository = new Repository();
  });

  afterEach(() => {
    repository.close();
  });

  describe("nextVersion", () => {
    test("next minor after the highest tag", () => {
      repository.release("v0.99.3", changelogText());
      repository.release("v0.100.0", changelogText());
      repository.release("not-a-version", changelogText());
      assert.equal(nextVersion(repository.git), "0.101.0");
    });
  });

  describe("plan", () => {
    const MERGED_AT = "2026-12-10T11:00:00Z";
    const LABELED = {
      event: "labeled",
      label: { name: "release" },
      actor: { login: "maintainer" },
      created_at: "2026-12-10T10:00:00Z",
    };
    const LABELED_BY_WRITER = {
      ...LABELED,
      actor: { login: "writer" },
    };
    const LABELED_BY_UNKNOWN = {
      ...LABELED,
      actor: { login: "renamed" },
    };
    const OTHER_LABEL = {
      event: "labeled",
      label: { name: "bug" },
      actor: { login: "maintainer" },
      created_at: "2026-12-10T10:00:00Z",
    };
    const ROLES = {
      "repos/owner/repo/collaborators/maintainer/permission": [
        access("maintain", true),
      ],
      "repos/owner/repo/collaborators/writer/permission": [
        access("write", false),
      ],
      "repos/owner/repo/collaborators/renamed/permission": [
        new NotFoundError("renamed is not a user"),
      ],
    };
    let labeled: string;
    let unlabeled: string;

    beforeEach(() => {
      repository.release("v0.680.0", changelogText());
      labeled = repository.commit(changelogText("- Fix (#2)"));
      unlabeled = repository.commit(changelogText("- Fix (#2)", "- Add (#3)"));
    });

    const pullRequest = (number: number, sha: string) => ({
      number,
      merge_commit_sha: sha,
      merged_at: MERGED_AT,
    });
    const pulls = (sha: string, ...bodies: unknown[]) => ({
      [`repos/owner/repo/commits/${sha}/pulls`]: bodies,
    });
    const events = (number: number, ...pages: unknown[]) => ({
      [`repos/owner/repo/issues/${number}/events`]: [pages],
    });
    const run = (responses: Record<string, unknown[]>, sha = unlabeled) =>
      plan(
        repository.git,
        GitHub.createNull({ ...ROLES, ...responses }),
        sha,
        () => {},
      );
    const labeledMerge = () => ({
      ...pulls(labeled, [pullRequest(2, labeled)]),
      ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
      ...events(2, [LABELED]),
    });

    test("releases when the head was labeled", async () => {
      const responses = {
        ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
        ...events(3, [LABELED]),
      };
      assert.equal(await run(responses), "0.681.0");
    });

    test("releases when an earlier merge was labeled", async () => {
      const responses = {
        ...pulls(labeled, [pullRequest(2, labeled)]),
        ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
        ...events(2, [LABELED]),
      };
      assert.equal(await run(responses), "0.681.0");
    });

    test("reads every page of label events", async () => {
      const responses = {
        ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
        ...events(3, [OTHER_LABEL], [LABELED]),
      };
      assert.equal(await run(responses), "0.681.0");
    });

    test("waits for GitHub to link the head to its pull request", async () => {
      const responses = {
        ...pulls(unlabeled, [], [], [pullRequest(3, unlabeled)]),
        ...events(3, [LABELED]),
      };
      assert.equal(await run(responses), "0.681.0");
    });

    test("skips a pull request that didn't merge the commit", async () => {
      const responses = {
        ...pulls(unlabeled, [pullRequest(3, labeled)]),
        ...events(3, [LABELED]),
      };
      assert.equal(await run(responses), null);
    });

    test("skips when nothing was labeled", async () => {
      const responses = {
        ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
        ...events(3, [OTHER_LABEL]),
      };
      assert.equal(await run(responses), null);
    });

    test("skips a label a writer added", async () => {
      const responses = {
        ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
        ...events(3, [LABELED_BY_WRITER]),
      };
      assert.equal(await run(responses), null);
    });

    test("skips a label added by a login GitHub doesn't know", async () => {
      const responses = {
        ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
        ...events(3, [LABELED_BY_UNKNOWN]),
      };
      assert.equal(await run(responses), null);
    });

    test("releases for an earlier merge a maintainer labeled after a writer's", async () => {
      const responses = {
        ...pulls(labeled, [pullRequest(2, labeled)]),
        ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
        ...events(2, [LABELED]),
        ...events(3, [LABELED_BY_WRITER]),
      };
      assert.equal(await run(responses), "0.681.0");
    });

    test("skips commits without a pull request", async () => {
      assert.equal(await run({}), null);
    });

    test("skips merges before the last tag", async () => {
      repository.tag("v0.681.0", labeled);
      const responses = {
        ...pulls(labeled, [pullRequest(2, labeled)]),
        ...events(2, [LABELED]),
      };
      assert.equal(await run(responses), null);
    });

    test("finishes the release already tagged at the commit", async () => {
      repository.tag("v0.681.0", unlabeled);
      assert.equal(await run(labeledMerge()), "0.681.0");
    });

    test("finishes an older release tagged at the commit", async () => {
      repository.tag("v0.681.0", unlabeled);
      repository.release(
        "v0.682.0",
        changelogText("- Fix (#2)", "- Add (#3)", "- Add (#4)"),
      );
      assert.equal(await run(labeledMerge()), "0.681.0");
    });

    test("refuses a tag on a commit from before the release below it", async () => {
      repository.tag("v0.681.0", unlabeled);
      repository.tag("v0.682.0", labeled);
      await assert.rejects(
        run(labeledMerge(), labeled),
        /v0\.682\.0 is at \w+, which doesn't come after v0\.681\.0/,
      );
    });

    test("refuses a tag that isn't the next minor", async () => {
      repository.tag("v0.690.0", unlabeled);
      await assert.rejects(
        run(labeledMerge()),
        /v0\.690\.0 is at \w+, but the release after v0\.680\.0 is v0\.681\.0/,
      );
    });

    test("refuses a tag with no labeled merge since the release below it", async () => {
      repository.tag("v0.681.0", unlabeled);
      const responses = {
        ...pulls(labeled, [pullRequest(2, labeled)]),
        ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
        ...events(2, [OTHER_LABEL]),
      };
      await assert.rejects(
        run(responses),
        /no pull request merged since v0\.680\.0 had the release label/,
      );
    });

    test("refuses a tag whose only labeled merge a writer labeled", async () => {
      repository.tag("v0.681.0", unlabeled);
      const responses = {
        ...pulls(labeled, [pullRequest(2, labeled)]),
        ...pulls(unlabeled, [pullRequest(3, unlabeled)]),
        ...events(2, [LABELED_BY_WRITER]),
      };
      await assert.rejects(
        run(responses),
        /no pull request merged since v0\.680\.0 had the release label/,
      );
    });

    test("refuses a tag below every release", async () => {
      repository.tag("v0.1.0", unlabeled);
      await assert.rejects(
        run(labeledMerge()),
        /v0\.1\.0 is at \w+, but no release comes before it/,
      );
    });
  });

  describe("planManual", () => {
    let head: string;

    beforeEach(() => {
      repository.release("v0.680.0", changelogText());
      head = repository.commit(changelogText("- Fix (#2)"));
    });

    const role = (name: string, maintain = true) => ({
      "repos/owner/repo/collaborators/octocat/permission": [
        access(name, maintain),
      ],
    });
    const mainAt = (sha: string) => ({
      "repos/owner/repo/git/ref/heads/main": [{ object: { sha } }],
    });
    const run = (
      responses: Record<string, unknown[]>,
      { sha = head, rerun = false } = {},
    ) =>
      planManual(
        repository.git,
        GitHub.createNull(responses),
        { sha, actor: "octocat", rerun },
        () => {},
      );

    test("releases main for a maintainer", async () => {
      assert.equal(await run(role("maintain")), "0.681.0");
    });

    test("releases main for an admin", async () => {
      assert.equal(await run(role("admin")), "0.681.0");
    });

    test("releases main for a custom role built on maintain", async () => {
      assert.equal(await run(role("Bypass Rulesets")), "0.681.0");
    });

    test("refuses a writer", async () => {
      await assert.rejects(
        run(role("write", false)),
        /Only maintainers and admins can start a release by hand, and octocat's role is write/,
      );
    });

    test("refuses a user with no role", async () => {
      await assert.rejects(run({}), /octocat's role is unknown/);
    });

    test("fails when GitHub can't say the role", async () => {
      const responses = {
        "repos/owner/repo/collaborators/octocat/permission": [
          new Error("HTTP 502"),
        ],
      };
      await assert.rejects(run(responses), /HTTP 502/);
    });

    test("refuses a commit older than the last release", async () => {
      const newer = repository.commit(
        changelogText("- Add (#3)", "- Fix (#2)"),
      );
      repository.tag("v0.681.0", newer);
      await assert.rejects(
        run(role("maintain")),
        /\w+ doesn't include v0\.681\.0, so releasing it would leave out what v0\.681\.0 shipped/,
      );
    });

    test("refuses when main is already released", async () => {
      repository.tag("v0.681.0", head);
      await assert.rejects(
        run(role("maintain")),
        /v0\.681\.0 is already at \w+, so there's nothing new to release/,
      );
    });

    test("re-run releases when main hasn't moved", async () => {
      const responses = { ...role("maintain"), ...mainAt(head) };
      assert.equal(await run(responses, { rerun: true }), "0.681.0");
    });

    test("re-run refuses when main has moved", async () => {
      const newer = repository.commit(
        changelogText("- Add (#3)", "- Fix (#2)"),
      );
      const responses = { ...role("maintain"), ...mainAt(newer) };
      await assert.rejects(
        run(responses, { rerun: true }),
        /main is at \w+, not \w+, so this run would release an older commit/,
      );
    });

    test("re-run finishes the release it tagged", async () => {
      repository.tag("v0.681.0", head);
      assert.equal(await run(role("maintain"), { rerun: true }), "0.681.0");
    });

    test("re-run refuses a tag that isn't the next minor", async () => {
      repository.tag("v0.690.0", head);
      await assert.rejects(
        run(role("maintain"), { rerun: true }),
        /the release after v0\.680\.0 is v0\.681\.0/,
      );
    });

    test("re-run refuses a writer", async () => {
      repository.tag("v0.681.0", head);
      await assert.rejects(
        run(role("write", false), { rerun: true }),
        /octocat's role is write/,
      );
    });
  });

  describe("notes", () => {
    test("bullets added since the previous tag", () => {
      repository.release("v0.681.0", changelogText("- Fix (#2)"));
      repository.commit(
        changelogText("- Add (#4)", "- Add (#3)", "- Fix (#2)"),
      );
      assert.equal(notes(repository.git, "0.682.0"), "- Add (#4)\n- Add (#3)");
    });

    test("no changes", () => {
      repository.release("v0.681.0", changelogText("- Fix (#2)"));
      repository.commit(changelogText("- Fix (#2)"));
      assert.equal(notes(repository.git, "0.682.0"), "No user-facing changes");
    });

    test("first release from the changes section", () => {
      repository.release(
        "v0.680.0",
        `# Changelog\n\n## Unreleased\n\n- Fix (#2)\n\n${OLD_RELEASES}`,
      );
      repository.commit(changelogText("- Add (#3)", "- Fix (#2)"));
      assert.equal(notes(repository.git, "0.681.0"), "- Add (#3)\n- Fix (#2)");
    });

    test("notices added since the previous tag", () => {
      repository.release("v0.681.0", changelogText("- Fix (#2)"));
      repository.commit(changelogText("- Add (#3)", "- Fix (#2)", "", NOTICE));
      assert.equal(notes(repository.git, "0.682.0"), `- Add (#3)\n\n${NOTICE}`);
    });

    test("notices already released", () => {
      repository.release("v0.681.0", changelogText("- Fix (#2)", "", NOTICE));
      repository.commit(changelogText("- Add (#3)", "- Fix (#2)", "", NOTICE));
      assert.equal(notes(repository.git, "0.682.0"), "- Add (#3)");
    });

    test("re-run after tagging", () => {
      repository.release("v0.681.0", changelogText("- Fix (#2)"));
      repository.release("v0.682.0", changelogText("- Add (#3)", "- Fix (#2)"));
      assert.equal(notes(repository.git, "0.682.0"), "- Add (#3)");
    });

    test("no changes section", () => {
      repository.release("v0.681.0", changelogText("- Fix (#2)"));
      repository.commit(
        `# Changelog\n\n## Unreleased\n\n- Add (#3)\n\n${OLD_RELEASES}`,
      );
      assert.throws(() => notes(repository.git, "0.682.0"), ChangelogError);
    });
  });

  describe("changelog", () => {
    test("headings for each release", () => {
      repository.release("v0.680.0", `# Changelog\n\n${OLD_RELEASES}`);
      repository.release(
        "v0.681.0",
        changelogText("- Fix (#2)"),
        "2026-12-11T12:00:00Z",
      );
      repository.release(
        "v0.682.0",
        changelogText("- Fix (#2)"),
        "2026-12-12T12:00:00Z",
      );
      repository.commit(
        changelogText("- Add (#3)", "- Fix (#2)"),
        "2026-12-14T12:00:00Z",
      );

      const expected = [
        "# Changelog",
        "",
        "## v0.683.0 (2026-12-14)",
        "",
        "- Add (#3)",
        "",
        "## v0.682.0 (2026-12-12)",
        "",
        "No user-facing changes",
        "",
        "## v0.681.0 (2026-12-11)",
        "",
        "- Fix (#2)",
        "",
        OLD_RELEASES,
      ].join("\n");
      assert.equal(changelog(repository.git, "0.683.0"), expected);
    });

    test("dates in UTC", () => {
      repository.release("v0.680.0", `# Changelog\n\n${OLD_RELEASES}`);
      repository.release(
        "v0.681.0",
        changelogText("- Fix (#2)"),
        "2026-12-11T17:30:00-08:00",
      );
      repository.commit(
        changelogText("- Add (#3)", "- Fix (#2)"),
        "2026-12-14T17:30:00-08:00",
      );
      const rendered = changelog(repository.git, "0.682.0");
      assert.match(rendered, /## v0\.682\.0 \(2026-12-15\)/);
      assert.match(rendered, /## v0\.681\.0 \(2026-12-12\)/);
    });

    test("heading with trailing whitespace", () => {
      repository.release("v0.680.0", `# Changelog\n\n${OLD_RELEASES}`);
      repository.commit(
        changelogText("- Fix (#2)").replace(CHANGES, `${CHANGES} `),
        "2026-12-11T12:00:00Z",
      );
      assert.match(
        changelog(repository.git, "0.681.0"),
        /## v0\.681\.0 \(2026-12-11\)\n\n- Fix \(#2\)\n/,
      );
    });
  });
});
