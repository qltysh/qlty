import io
import os
import subprocess
import tempfile
import unittest

from release import GitHub, Git, changelog, changes, labeled_at_merge, next_version, notes, plan

OLD_RELEASES = """## v0.680.0 (2026-12-09)

### Fixed

- Update `zip` (#3092)
"""


def changelog_text(*bullets):
    return "\n".join(["# Changelog", "", "## Changes", "", *bullets, "", OLD_RELEASES])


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
    LABELED = [{"event": "labeled", "label": {"name": "release"}, "created_at": "2026-12-10T10:00:00Z"}]

    def setUp(self):
        super().setUp()
        self.repository.commit(changelog_text(), tag="v0.680.0")
        self.labeled = self.repository.commit(changelog_text("- Fix (#2)"))
        self.unlabeled = self.repository.commit(changelog_text("- Fix (#2)", "- Add (#3)"))

    def plan(self, pulls, events):
        return plan(self.git, GitHub.create_null(pulls=pulls, events=events), self.unlabeled, log=io.StringIO())

    def test_releases_when_the_head_was_labeled(self):
        pulls = {self.unlabeled: {"number": 3, "merged_at": self.MERGED_AT}}
        self.assertEqual(self.plan(pulls, {3: self.LABELED}), "0.681.0")

    def test_releases_when_an_earlier_merge_was_labeled(self):
        pulls = {
            self.labeled: {"number": 2, "merged_at": self.MERGED_AT},
            self.unlabeled: {"number": 3, "merged_at": self.MERGED_AT},
        }
        self.assertEqual(self.plan(pulls, {2: self.LABELED}), "0.681.0")

    def test_skips_when_nothing_was_labeled(self):
        pulls = {self.unlabeled: {"number": 3, "merged_at": self.MERGED_AT}}
        self.assertIsNone(self.plan(pulls, {}))

    def test_skips_commits_without_a_pull_request(self):
        self.assertIsNone(self.plan({}, {}))

    def test_skips_merges_before_the_last_tag(self):
        self.git.run("tag", "v0.681.0", self.unlabeled)
        pulls = {self.labeled: {"number": 2, "merged_at": self.MERGED_AT}}
        self.assertIsNone(self.plan(pulls, {2: self.LABELED}))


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


class ChangelogTest(RepositoryTestCase):
    def test_headings_for_each_release(self):
        self.repository.commit("# Changelog\n\n" + OLD_RELEASES, tag="v0.680.0")
        self.repository.commit(changelog_text("- Fix (#2)"), date="2026-12-11T12:00:00Z", tag="v0.681.0")
        self.repository.commit(changelog_text("- Fix (#2)"), date="2026-12-12T12:00:00Z", tag="v0.682.0")
        self.repository.commit(changelog_text("- Add (#3)", "- Fix (#2)"))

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
        self.assertEqual(changelog(self.git, "0.683.0", "2026-12-14"), expected)


if __name__ == "__main__":
    unittest.main()
