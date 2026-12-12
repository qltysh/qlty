import io
import os
import subprocess
import tempfile
import unittest

from changelog import ChangelogError, changelog, changes, check, notes
from release import GitHub, Git, labeled_at_merge, next_version, plan

OLD_RELEASES = """## v0.680.0 (2026-12-09)

### Fixed

- Update `zip` (#3092)
"""


CHANGES = "## Changes"


def changelog_text(*bullets):
    return "\n".join(["# Changelog", "", CHANGES, "", *bullets, "", OLD_RELEASES])


class Repository:
    def __init__(self):
        self.directory = tempfile.TemporaryDirectory()
        self.git = Git(self.directory.name)
        self.git.run("init", "--quiet", "--initial-branch=main")
        self.git.run("config", "user.email", "test@example.com")
        self.git.run("config", "user.name", "Test")
        self.git.run("config", "commit.gpgsign", "false")
        self.git.run("config", "tag.gpgsign", "false")
        self.git.run("config", "core.hooksPath", os.devnull)

    def commit(self, text, date="2026-12-10T12:00:00Z", tag=None):
        with open(f"{self.directory.name}/CHANGELOG.md", "w") as file:
            file.write(text)
        self.git.run("add", "CHANGELOG.md")
        subprocess.run(
            ["git", "commit", "--quiet", "--allow-empty", "-m", "change"],
            cwd=self.directory.name,
            check=True,
            env={**os.environ, "GIT_COMMITTER_DATE": date, "GIT_AUTHOR_DATE": date},
        )
        sha = self.git.run("rev-parse", "HEAD").stdout.strip()
        if tag:
            self.git.run("tag", tag)
        return sha

    def close(self):
        self.directory.cleanup()


class RepositoryTestCase(unittest.TestCase):
    def setUp(self):
        self.repository = Repository()
        self.git = self.repository.git

    def tearDown(self):
        self.repository.close()


class ChangesTest(unittest.TestCase):
    def test_bullets(self):
        text = changelog_text("- Fix `qlty check` (#2)", "- Add `qlty fmt --all` (#1)")
        self.assertEqual(changes(text), ["- Fix `qlty check` (#2)", "- Add `qlty fmt --all` (#1)"])

    def test_wrapped_bullet(self):
        text = changelog_text("- Fix `qlty check`", "  on Windows (#2)")
        self.assertEqual(changes(text), ["- Fix `qlty check`\n  on Windows (#2)"])

    def test_subheadings_are_ignored(self):
        text = changelog_text("### Fixed", "", "- Fix `qlty check` (#2)")
        self.assertEqual(changes(text), ["- Fix `qlty check` (#2)"])

    def test_empty(self):
        self.assertEqual(changes(changelog_text()), [])

    def test_no_heading(self):
        self.assertIsNone(changes("# Changelog\n\n" + OLD_RELEASES))


class CheckTest(unittest.TestCase):
    def test_changes_first(self):
        self.assertIsNone(check(changelog_text("- Fix (#2)")))

    def test_notice_before_the_releases(self):
        self.assertIsNone(check(changelog_text("- Fix (#2)", "", "## Notice: Plugins reinstall once", "", "Text")))

    def test_trailing_whitespace(self):
        self.assertIsNone(check(changelog_text("- Fix (#2)").replace(CHANGES, CHANGES + "  ")))

    def test_another_section_before_the_releases(self):
        text = changelog_text("- Fix (#2)", "", "## Unreleased", "", "- Add (#3)")
        with self.assertRaisesRegex(ChangelogError, "'## Unreleased' comes before the releases"):
            check(text)

    def test_another_section_first(self):
        text = changelog_text("- Fix (#2)").replace(CHANGES, "## Unreleased\n\n- Add (#3)\n\n" + CHANGES)
        with self.assertRaisesRegex(ChangelogError, "must start with a '## Changes' section, but starts with '## Unreleased'"):
            check(text)

    def test_no_changes_section(self):
        with self.assertRaisesRegex(ChangelogError, "but starts with '## v0.680.0"):
            check("# Changelog\n\n" + OLD_RELEASES)


class LabeledAtMergeTest(unittest.TestCase):
    def test_labeled_before_merge(self):
        events = [{"event": "labeled", "label": {"name": "release"}, "created_at": "2026-12-10T10:00:00Z"}]
        self.assertTrue(labeled_at_merge(events, "2026-12-10T11:00:00Z"))

    def test_labeled_after_merge(self):
        events = [{"event": "labeled", "label": {"name": "release"}, "created_at": "2026-12-10T12:00:00Z"}]
        self.assertFalse(labeled_at_merge(events, "2026-12-10T11:00:00Z"))

    def test_unlabeled_before_merge(self):
        events = [
            {"event": "labeled", "label": {"name": "release"}, "created_at": "2026-12-10T09:00:00Z"},
            {"event": "unlabeled", "label": {"name": "release"}, "created_at": "2026-12-10T10:00:00Z"},
        ]
        self.assertFalse(labeled_at_merge(events, "2026-12-10T11:00:00Z"))

    def test_unlabeled_after_merge(self):
        events = [
            {"event": "labeled", "label": {"name": "release"}, "created_at": "2026-12-10T09:00:00Z"},
            {"event": "unlabeled", "label": {"name": "release"}, "created_at": "2026-12-10T12:00:00Z"},
        ]
        self.assertTrue(labeled_at_merge(events, "2026-12-10T11:00:00Z"))

    def test_other_label(self):
        events = [{"event": "labeled", "label": {"name": "bug"}, "created_at": "2026-12-10T10:00:00Z"}]
        self.assertFalse(labeled_at_merge(events, "2026-12-10T11:00:00Z"))


class NextVersionTest(RepositoryTestCase):
    def test_next_minor_after_highest_tag(self):
        self.repository.commit(changelog_text(), tag="v0.99.3")
        self.repository.commit(changelog_text(), tag="v0.100.0")
        self.repository.commit(changelog_text(), tag="not-a-version")
        self.assertEqual(next_version(self.git), "0.101.0")


class PlanTest(RepositoryTestCase):
    MERGED_AT = "2026-12-10T11:00:00Z"
    LABELED = {"event": "labeled", "label": {"name": "release"}, "created_at": "2026-12-10T10:00:00Z"}
    OTHER_LABEL = {"event": "labeled", "label": {"name": "bug"}, "created_at": "2026-12-10T10:00:00Z"}

    def setUp(self):
        super().setUp()
        self.repository.commit(changelog_text(), tag="v0.680.0")
        self.labeled = self.repository.commit(changelog_text("- Fix (#2)"))
        self.unlabeled = self.repository.commit(changelog_text("- Fix (#2)", "- Add (#3)"))

    def pull_request(self, number, sha):
        return {"number": number, "merge_commit_sha": sha, "merged_at": self.MERGED_AT}

    def pulls(self, sha, *bodies):
        return {f"repos/owner/repo/commits/{sha}/pulls": list(bodies)}

    def events(self, number, *pages):
        return {f"repos/owner/repo/issues/{number}/events": [list(pages)]}

    def plan(self, responses):
        return plan(self.git, GitHub.create_null(responses=responses), self.unlabeled, log=io.StringIO())

    def test_releases_when_the_head_was_labeled(self):
        responses = {
            **self.pulls(self.unlabeled, [self.pull_request(3, self.unlabeled)]),
            **self.events(3, [self.LABELED]),
        }
        self.assertEqual(self.plan(responses), "0.681.0")

    def test_releases_when_an_earlier_merge_was_labeled(self):
        responses = {
            **self.pulls(self.labeled, [self.pull_request(2, self.labeled)]),
            **self.pulls(self.unlabeled, [self.pull_request(3, self.unlabeled)]),
            **self.events(2, [self.LABELED]),
        }
        self.assertEqual(self.plan(responses), "0.681.0")

    def test_reads_every_page_of_label_events(self):
        responses = {
            **self.pulls(self.unlabeled, [self.pull_request(3, self.unlabeled)]),
            **self.events(3, [self.OTHER_LABEL], [self.LABELED]),
        }
        self.assertEqual(self.plan(responses), "0.681.0")

    def test_waits_for_github_to_link_the_head_to_its_pull_request(self):
        responses = {
            **self.pulls(self.unlabeled, [], [], [self.pull_request(3, self.unlabeled)]),
            **self.events(3, [self.LABELED]),
        }
        self.assertEqual(self.plan(responses), "0.681.0")

    def test_skips_a_pull_request_that_did_not_merge_the_commit(self):
        responses = {
            **self.pulls(self.unlabeled, [self.pull_request(3, self.labeled)]),
            **self.events(3, [self.LABELED]),
        }
        self.assertIsNone(self.plan(responses))

    def test_skips_when_nothing_was_labeled(self):
        responses = {
            **self.pulls(self.unlabeled, [self.pull_request(3, self.unlabeled)]),
            **self.events(3, [self.OTHER_LABEL]),
        }
        self.assertIsNone(self.plan(responses))

    def test_skips_commits_without_a_pull_request(self):
        self.assertIsNone(self.plan({}))

    def test_skips_merges_before_the_last_tag(self):
        self.git.run("tag", "v0.681.0", self.labeled)
        responses = {
            **self.pulls(self.labeled, [self.pull_request(2, self.labeled)]),
            **self.events(2, [self.LABELED]),
        }
        self.assertIsNone(self.plan(responses))

    def test_finishes_the_release_already_tagged_at_the_commit(self):
        self.git.run("tag", "v0.681.0", self.unlabeled)
        self.assertEqual(self.plan({}), "0.681.0")

    def test_finishes_an_older_release_tagged_at_the_commit(self):
        self.git.run("tag", "v0.681.0", self.unlabeled)
        self.repository.commit(changelog_text("- Fix (#2)", "- Add (#3)", "- Add (#4)"), tag="v0.682.0")
        self.assertEqual(self.plan({}), "0.681.0")


class NotesTest(RepositoryTestCase):
    def test_bullets_added_since_the_previous_tag(self):
        self.repository.commit(changelog_text("- Fix (#2)"), tag="v0.681.0")
        self.repository.commit(changelog_text("- Add (#4)", "- Add (#3)", "- Fix (#2)"))
        self.assertEqual(notes(self.git, "0.682.0"), "- Add (#4)\n- Add (#3)")

    def test_no_changes(self):
        self.repository.commit(changelog_text("- Fix (#2)"), tag="v0.681.0")
        self.repository.commit(changelog_text("- Fix (#2)"))
        self.assertEqual(notes(self.git, "0.682.0"), "No user-facing changes")

    def test_first_release_from_the_changes_section(self):
        self.repository.commit("# Changelog\n\n## Unreleased\n\n- Fix (#2)\n\n" + OLD_RELEASES, tag="v0.680.0")
        self.repository.commit(changelog_text("- Add (#3)", "- Fix (#2)"))
        self.assertEqual(notes(self.git, "0.681.0"), "- Add (#3)\n- Fix (#2)")

    def test_rerun_after_tagging(self):
        self.repository.commit(changelog_text("- Fix (#2)"), tag="v0.681.0")
        self.repository.commit(changelog_text("- Add (#3)", "- Fix (#2)"), tag="v0.682.0")
        self.assertEqual(notes(self.git, "0.682.0"), "- Add (#3)")

    def test_no_changes_section(self):
        self.repository.commit(changelog_text("- Fix (#2)"), tag="v0.681.0")
        self.repository.commit("# Changelog\n\n## Unreleased\n\n- Add (#3)\n\n" + OLD_RELEASES)
        with self.assertRaises(ChangelogError):
            notes(self.git, "0.682.0")


class ChangelogTest(RepositoryTestCase):
    def test_headings_for_each_release(self):
        self.repository.commit("# Changelog\n\n" + OLD_RELEASES, tag="v0.680.0")
        self.repository.commit(changelog_text("- Fix (#2)"), date="2026-12-11T12:00:00Z", tag="v0.681.0")
        self.repository.commit(changelog_text("- Fix (#2)"), date="2026-12-12T12:00:00Z", tag="v0.682.0")
        self.repository.commit(changelog_text("- Add (#3)", "- Fix (#2)"), date="2026-12-14T12:00:00Z")

        expected = "\n".join(
            [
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
            ]
        )
        self.assertEqual(changelog(self.git, "0.683.0"), expected)

    def test_dates_in_utc(self):
        self.repository.commit("# Changelog\n\n" + OLD_RELEASES, tag="v0.680.0")
        self.repository.commit(changelog_text("- Fix (#2)"), date="2026-12-11T17:30:00-08:00", tag="v0.681.0")
        self.repository.commit(changelog_text("- Add (#3)", "- Fix (#2)"), date="2026-12-14T17:30:00-08:00")
        rendered = changelog(self.git, "0.682.0")
        self.assertIn("## v0.682.0 (2026-12-15)", rendered)
        self.assertIn("## v0.681.0 (2026-12-12)", rendered)

    def test_heading_with_trailing_whitespace(self):
        self.repository.commit("# Changelog\n\n" + OLD_RELEASES, tag="v0.680.0")
        self.repository.commit(changelog_text("- Fix (#2)").replace(CHANGES, CHANGES + " "), date="2026-12-11T12:00:00Z")
        self.assertIn("## v0.681.0 (2026-12-11)\n\n- Fix (#2)\n", changelog(self.git, "0.681.0"))


if __name__ == "__main__":
    unittest.main()
