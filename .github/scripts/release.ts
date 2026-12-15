// Decide, number and describe a Qlty CLI release.
//
// plan       Print the version to release for a push to main, or nothing.
// notes      Print the release notes for a version.
// changelog  Print CHANGELOG.md with a heading for every release.
// check      Fail unless CHANGELOG.md starts with the changes section.

import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { parseArgs } from "node:util";
import {
  ChangelogError,
  type History,
  changelog,
  check,
  compareVersions,
  notes,
  parseVersion,
  tagVersion,
} from "./changelog.ts";

const RELEASE_LABEL = "release";
const PULL_REQUEST_ATTEMPTS = 5;
const PULL_REQUEST_RETRY_MS = 5000;

interface PullRequest {
  number: number;
  merge_commit_sha?: string | null;
  merged_at?: string | null;
}

export interface IssueEvent {
  event?: string;
  label?: { name?: string } | null;
  actor?: { login?: string } | null;
  created_at?: string;
}

/** A user's role in the repository, such as write or a custom role's name, and whether it includes maintain. */
interface Access {
  role: string;
  canMaintain: boolean;
}

type Api = (path: string, paginate: boolean) => unknown;
type Sleep = (ms: number) => Promise<unknown>;

const NO_ACCESS: Access = { role: "unknown", canMaintain: false };

export class NotFoundError extends Error {}

export class Git implements History {
  readonly cwd: string | undefined;

  constructor(cwd?: string) {
    this.cwd = cwd;
  }

  run(
    args: string[],
    { check = true } = {},
  ): { status: number | null; stdout: string; stderr: string } {
    const result = spawnSync("git", args, {
      cwd: this.cwd,
      encoding: "utf8",
      env: { ...process.env, TZ: "UTC" },
    });
    if (check && result.status !== 0) {
      throw new Error(`git ${args.join(" ")} failed: ${result.stderr.trim()}`);
    }
    return result;
  }

  /** Every vX.Y.Z tag, or every one at a commit, highest version first. */
  releaseTags(at?: string): string[] {
    const pointsAt = at ? ["--points-at", at] : [];
    return this.run(["tag", "--list", ...pointsAt, "v*"])
      .stdout.split(/\s+/)
      .filter(
        (tag) => tag.startsWith("v") && parseVersion(tag.slice(1)) !== null,
      )
      .sort((a, b) => compareVersions(tagVersion(b), tagVersion(a)));
  }

  isAncestor(ancestor: string, commit: string): boolean {
    const args = ["merge-base", "--is-ancestor", ancestor, commit];
    const result = this.run(args, { check: false });
    if (result.status !== 0 && result.status !== 1) {
      throw new Error(`git ${args.join(" ")} failed: ${result.stderr.trim()}`);
    }
    return result.status === 0;
  }

  firstParentCommits(since: string, until: string): string[] {
    return this.run(["rev-list", "--first-parent", `${since}..${until}`])
      .stdout.split(/\s+/)
      .filter(Boolean);
  }

  changelogAt(ref: string): string {
    const result = this.run(["show", `${ref}:CHANGELOG.md`], { check: false });
    return result.status === 0 ? result.stdout : "";
  }

  commitDate(ref: string): string {
    return this.run([
      "log",
      "-1",
      "--format=%cd",
      "--date=format-local:%Y-%m-%d",
      ref,
    ]).stdout.trim();
  }
}

/** Pull requests and their label events, through the gh CLI. */
export class GitHub {
  readonly repository: string;
  readonly #api: Api;
  readonly #sleep: Sleep;

  constructor({
    repository,
    api,
    sleep,
  }: {
    repository: string;
    api: Api;
    sleep: Sleep;
  }) {
    this.repository = repository;
    this.#api = api;
    this.#sleep = sleep;
  }

  static create(repository: string): GitHub {
    return new GitHub({ repository, api: ghApi, sleep: delay });
  }

  /** responses maps an API path to the bodies gh prints for it, one per call, repeating the last, and throws a body that's an Error. */
  static createNull(responses: Record<string, unknown[]> = {}): GitHub {
    const remaining = new Map(
      Object.entries(responses).map(([path, bodies]) => [path, [...bodies]]),
    );
    const api: Api = (path) => {
      const bodies = remaining.get(path) ?? [[]];
      const body = bodies.length > 1 ? bodies.shift() : bodies[0];
      if (body instanceof Error) {
        throw body;
      }
      return body;
    };
    return new GitHub({ repository: "owner/repo", api, sleep: async () => {} });
  }

  /** The pull request whose merge made sha. GitHub can take a few seconds to link a new merge to it. */
  async mergedPullRequest(
    sha: string,
    attempts = 1,
  ): Promise<PullRequest | null> {
    for (let attempt = 0; attempt < attempts; attempt++) {
      if (attempt > 0) {
        await this.#sleep(PULL_REQUEST_RETRY_MS);
      }
      const pulls = this.#api(
        `repos/${this.repository}/commits/${sha}/pulls`,
        false,
      ) as PullRequest[];
      const pull = pulls.find(
        (pull) => pull.merge_commit_sha === sha && pull.merged_at,
      );
      if (pull) {
        return pull;
      }
    }
    return null;
  }

  issueEvents(number: number): IssueEvent[] {
    const pages = this.#api(
      `repos/${this.repository}/issues/${number}/events`,
      true,
    ) as IssueEvent[][];
    return pages.flat();
  }

  /** Admins have the maintain permission too, and so does a custom role built on maintain, which has its own name. */
  access(login: string): Access {
    let body: {
      role_name?: string;
      user?: { permissions?: { maintain?: boolean } } | null;
    };
    try {
      body = this.#api(
        `repos/${this.repository}/collaborators/${encodeURIComponent(login)}/permission`,
        false,
      ) as typeof body;
    } catch (error) {
      if (error instanceof NotFoundError) {
        return NO_ACCESS;
      }
      throw error;
    }
    return {
      role: body.role_name || NO_ACCESS.role,
      canMaintain: body.user?.permissions?.maintain === true,
    };
  }

  branchHead(branch: string): string | null {
    const body = this.#api(
      `repos/${this.repository}/git/ref/heads/${branch}`,
      false,
    ) as { object?: { sha?: string } };
    return body.object?.sha ?? null;
  }
}

function ghApi(path: string, paginate: boolean): unknown {
  const args = ["api", path, ...(paginate ? ["--paginate", "--slurp"] : [])];
  let stdout: string;
  try {
    stdout = execFileSync("gh", args, {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "inherit"],
    });
  } catch (error) {
    if (isNotFound(error)) {
      throw new NotFoundError(`${path} was not found`);
    }
    throw error;
  }
  return JSON.parse(stdout);
}

// gh prints the error response on stdout, such as {"message":"x is not a user","status":"404"}.
function isNotFound(error: unknown): boolean {
  const stdout = (error as { stdout?: unknown }).stdout;
  if (typeof stdout !== "string") {
    return false;
  }
  try {
    return (JSON.parse(stdout) as { status?: unknown }).status === "404";
  } catch {
    return false;
  }
}

class RefusedReleaseError extends Error {}

function nextMinor(tag: string): string {
  const [major, minor] = tagVersion(tag);
  return `${major}.${minor + 1}.0`;
}

export function nextVersion(git: Git): string {
  const [highest] = git.releaseTags();
  if (highest === undefined) {
    throw new Error("No vX.Y.Z tag to release after");
  }
  return nextMinor(highest);
}

function createdAt(event: IssueEvent): string {
  return event.created_at ?? "";
}

function byCreatedAt(a: IssueEvent, b: IssueEvent): number {
  return createdAt(a) < createdAt(b) ? -1 : createdAt(a) > createdAt(b) ? 1 : 0;
}

/** The event that added the label, if the label was on the pull request when it merged. */
export function labelAtMerge(
  events: IssueEvent[],
  mergedAt: string,
  label = RELEASE_LABEL,
): IssueEvent | null {
  let added: IssueEvent | null = null;
  for (const event of [...events].sort(byCreatedAt)) {
    if (
      (event.event === "labeled" || event.event === "unlabeled") &&
      event.label?.name === label &&
      createdAt(event) <= mergedAt
    ) {
      added = event.event === "labeled" ? event : null;
    }
  }
  return added;
}

/**
 * The first pull request merged after since, up to sha, that had the release label when it merged. The label counts
 * only when a maintainer or admin added it, so the people who can release with a label are those who can by hand.
 */
async function labeledMerge(
  git: Git,
  github: GitHub,
  since: string,
  sha: string,
  log: (message: string) => void,
): Promise<PullRequest | null> {
  const commits = git.firstParentCommits(since, sha);
  for (const commit of commits) {
    const attempts = commit === commits[0] ? PULL_REQUEST_ATTEMPTS : 1;
    const pull = await github.mergedPullRequest(commit, attempts);
    const added = pull?.merged_at
      ? labelAtMerge(github.issueEvents(pull.number), pull.merged_at)
      : null;
    if (pull === null || added === null) {
      continue;
    }

    const login = added.actor?.login;
    const { role, canMaintain } =
      login === undefined ? NO_ACCESS : github.access(login);
    if (canMaintain) {
      return pull;
    }
    log(
      `#${pull.number} had the ${RELEASE_LABEL} label, but ${login ?? "an unknown user"} added it and their role is ${role}, so it doesn't count`,
    );
  }
  return null;
}

/**
 * The release tag below tagged, once tagged is a tag a run of this pipeline could have made at sha.
 *
 * Anyone who can push a vX.Y.Z tag could otherwise tag an older commit, such as one from before a security fix, and
 * re-run its build to publish it as a newer version. So the tag must be the next minor after the release below it, and
 * that release must come before sha.
 */
function checkTag(git: Git, tagged: string, sha: string): string {
  const previous = git
    .releaseTags()
    .find((tag) => compareVersions(tagVersion(tag), tagVersion(tagged)) < 0);
  if (previous === undefined) {
    throw new RefusedReleaseError(
      `${tagged} is at ${sha}, but no release comes before it`,
    );
  }

  const expected = `v${nextMinor(previous)}`;
  if (tagged !== expected) {
    throw new RefusedReleaseError(
      `${tagged} is at ${sha}, but the release after ${previous} is ${expected}`,
    );
  }

  if (!git.isAncestor(previous, sha)) {
    throw new RefusedReleaseError(
      `${tagged} is at ${sha}, which doesn't come after ${previous}`,
    );
  }

  return previous;
}

async function finishLabeledRelease(
  git: Git,
  github: GitHub,
  tagged: string,
  sha: string,
  log: (message: string) => void,
): Promise<string> {
  const previous = checkTag(git, tagged, sha);
  if ((await labeledMerge(git, github, previous, sha, log)) === null) {
    throw new RefusedReleaseError(
      `${tagged} is at ${sha}, but no pull request merged since ${previous} had the ${RELEASE_LABEL} label`,
    );
  }

  log(`${tagged} is at ${sha}, so this run finishes that release`);
  return tagged.slice(1);
}

/**
 * The version to release at sha, or null.
 *
 * Any pull request merged since the last release that had the release label when it merged starts a release, not
 * only the one at sha, so a newer push picks up a labeled merge whose run it replaced in the queue. When a release's
 * tag is already at sha, a run that tagged it is running again, so it finishes that release.
 */
export async function plan(
  git: Git,
  github: GitHub,
  sha: string,
  log: (message: string) => void = console.error,
): Promise<string | null> {
  const [tagged] = git.releaseTags(sha);
  if (tagged !== undefined) {
    return finishLabeledRelease(git, github, tagged, sha, log);
  }

  const [lastTag] = git.releaseTags();
  const pull = await labeledMerge(git, github, lastTag, sha, log);
  if (pull !== null) {
    const version = nextVersion(git);
    log(
      `#${pull.number} merged with the ${RELEASE_LABEL} label after ${lastTag}: v${version}`,
    );
    return version;
  }

  log(`No pull request merged since ${lastTag} had the ${RELEASE_LABEL} label`);
  return null;
}

/**
 * The version to release at sha, for a release a maintainer or admin started by hand.
 *
 * sha is main as it was when the run started. A re-run keeps the sha of the run it repeats, so it releases sha only if
 * main hasn't moved since, or finishes the release the run it repeats already tagged. A run that waited while a newer
 * commit was released refuses, so it can't publish an older commit as a higher version.
 */
export async function planManual(
  git: Git,
  github: GitHub,
  { sha, actor, rerun }: { sha: string; actor: string; rerun: boolean },
  log: (message: string) => void = console.error,
): Promise<string> {
  const { role, canMaintain } = github.access(actor);
  if (!canMaintain) {
    throw new RefusedReleaseError(
      `Only maintainers and admins can start a release by hand, and ${actor}'s role is ${role}`,
    );
  }

  const [tagged] = git.releaseTags(sha);
  if (tagged !== undefined && !rerun) {
    throw new RefusedReleaseError(
      `${tagged} is already at ${sha}, so there's nothing new to release`,
    );
  }
  if (tagged !== undefined) {
    checkTag(git, tagged, sha);
    log(`${tagged} is at ${sha}, so this run finishes that release`);
    return tagged.slice(1);
  }

  const [highest] = git.releaseTags();
  if (highest !== undefined && !git.isAncestor(highest, sha)) {
    throw new RefusedReleaseError(
      `${sha} doesn't include ${highest}, so releasing it would leave out what ${highest} shipped. Start a new release from main`,
    );
  }

  const head = rerun ? github.branchHead("main") : sha;
  if (head !== sha) {
    throw new RefusedReleaseError(
      `main is at ${head}, not ${sha}, so this run would release an older commit. Start a new release from main`,
    );
  }

  const version = nextVersion(git);
  log(`${actor} started a release of ${sha}: v${version}`);
  return version;
}

class UsageError extends Error {}

function required(value: string | undefined, name: string): string {
  if (value === undefined) {
    throw new UsageError(`${name} is required`);
  }
  return value;
}

async function main(argv: string[]): Promise<void> {
  const [command, ...rest] = argv;
  const { values } = parseArgs({
    args: rest,
    options: {
      sha: { type: "string" },
      version: { type: "string" },
      "manual-by": { type: "string" },
      rerun: { type: "boolean", default: false },
    },
  });
  const git = new Git();

  switch (command) {
    case "plan": {
      const github = GitHub.create(
        required(process.env.GITHUB_REPOSITORY, "GITHUB_REPOSITORY"),
      );
      const sha = required(values.sha, "--sha");
      const actor = values["manual-by"];
      const version =
        actor === undefined
          ? await plan(git, github, sha)
          : await planManual(git, github, { sha, actor, rerun: values.rerun });
      console.log(version ?? "");
      break;
    }
    case "notes":
      console.log(notes(git, required(values.version, "--version")));
      break;
    case "changelog":
      process.stdout.write(
        changelog(git, required(values.version, "--version")),
      );
      break;
    case "check":
      check(readFileSync("CHANGELOG.md", "utf8"));
      break;
    default:
      throw new UsageError(
        "Usage: release.ts plan --sha SHA [--manual-by LOGIN [--rerun]] | notes --version X.Y.Z | changelog --version X.Y.Z | check",
      );
  }
}

if (import.meta.main) {
  try {
    await main(process.argv.slice(2));
  } catch (error) {
    if (
      !(
        error instanceof ChangelogError ||
        error instanceof RefusedReleaseError ||
        error instanceof UsageError
      )
    ) {
      throw error;
    }
    console.error(error.message);
    process.exitCode = 1;
  }
}
