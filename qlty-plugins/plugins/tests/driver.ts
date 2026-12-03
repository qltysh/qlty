import { ChildProcess, execFile, ExecOptions, spawn } from "child_process";
import Debug, { Debugger } from "debug";
import * as fs from "fs";
import * as os from "os";
import path from "path";
import * as git from "simple-git";
import * as util from "util";
import { OPTIONS } from "./utils";
import semver from "semver";

interface Issue {
  tool: string;
  ruleKey: string;
  path: string;
  message: string;
}

const execFilePromise = util.promisify(execFile);

// execFile's own timeout only signals the direct child. Installers spawn npm,
// pip and gem, which outlive qlty on Windows, so the whole tree is killed.
const killProcessTree = async (child: ChildProcess) => {
  if (
    child.pid === undefined ||
    child.exitCode !== null ||
    child.signalCode !== null
  ) {
    return;
  }

  if (process.platform === "win32") {
    await execFilePromise("taskkill", [
      "/pid",
      String(child.pid),
      "/T",
      "/F",
    ]).catch(() => undefined);
  } else {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch {
      /* already exited */
    }
  }
};

const FIXTURES_DIR = "fixtures";
const TEMP_PREFIX = "plugins_";
const TEMP_SUBDIR = ".qlty/tmp";
const SNAPSHOTS_DIR = "__snapshots__";
export const REPO_ROOT = path.resolve(__dirname, "..");

// Tool installation downloads runtimes and packages, so it gets its own
// retry loop and time budget instead of counting against the check timeout.
const INSTALL_ATTEMPTS = 3;
const INSTALL_ATTEMPT_TIMEOUT_MS = 10 * 60 * 1000;
const INSTALL_RETRY_DELAY_MS = 5 * 1000;
export const SETUP_TIMEOUT_MS =
  INSTALL_ATTEMPTS * (INSTALL_ATTEMPT_TIMEOUT_MS + INSTALL_RETRY_DELAY_MS) +
  60 * 1000;

let TMPDIR = os.tmpdir();
if (process.platform === "win32") {
  // Manually override on Windows to avoid using 8.3 style paths, which throw off some snapshot comparisons
  // when scrubbing the sandbox path from the output. See: https://stackoverflow.com/questions/56620398
  TMPDIR = path.join(process.env.LOCALAPPDATA!, "Temp");
}

export const executionEnv = (sandbox: string) => {
  const { PWD, INIT_CWD, ...strippedEnv } = process.env;
  return {
    ...strippedEnv,
    QLTY_TELEMETRY: "off",
    // This is necessary to prevent launcher collision of non-atomic operations
    TMPDIR: path.resolve(sandbox, TEMP_SUBDIR),
    TEMP: path.resolve(sandbox, TEMP_SUBDIR),
    PATH: [
      path.resolve(REPO_ROOT, "..", "..", "target", "debug"),
      process.env.PATH,
    ].join(path.delimiter),
  };
};

const testCreationFilter = (input: string) => (file: string) => {
  // Don't copy snapshot files
  if (file.endsWith(".shot")) {
    return false;
  }

  // Only copy the input file if it matches the target
  const name = path.basename(file) || "";
  if (name.includes(".in") && input != name) {
    return false;
  }

  return true;
};

const restoreFixtureNames = (directory: string) => {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const source = path.join(directory, entry.name);
    if (entry.isDirectory()) {
      restoreFixtureNames(source);
    } else if (entry.isFile() && entry.name.endsWith(".fixture")) {
      const destination = source.slice(0, -".fixture".length);
      if (fs.existsSync(destination)) {
        throw new Error(`Fixture would overwrite ${destination}`);
      }
      fs.renameSync(source, destination);
    }
  }
};

export class QltyDriver {
  fixturesDir: string;
  sandboxPath: string;
  linterName: string;
  linterVersion: string;
  pluginDir: string;
  debug: Debugger;

  constructor(linterName: string, linterVersion: string) {
    this.pluginDir = path.resolve(REPO_ROOT, "linters", linterName);
    this.fixturesDir = path.resolve(this.pluginDir, FIXTURES_DIR);
    this.linterName = linterName;
    this.linterVersion = linterVersion;
    this.sandboxPath = fs.realpathSync(
      fs.mkdtempSync(path.resolve(TMPDIR, TEMP_PREFIX)),
    );
    this.debug = Debug(`qlty:${linterName}`);
  }

  copyFixture(input: string) {
    const input_path = path.join(this.fixturesDir, input);

    // Copy contents of input if it is a directory, otherwise copy the input file
    const stats = fs.statSync(input_path);
    if (stats.isDirectory()) {
      fs.cpSync(input_path, this.sandboxPath, {
        recursive: true,
      });
    } else {
      fs.cpSync(this.fixturesDir, this.sandboxPath, {
        recursive: true,
        filter: testCreationFilter(input),
      });
    }

    restoreFixtureNames(this.sandboxPath);
  }

  async setUp(input: string) {
    fs.mkdirSync(path.resolve(this.sandboxPath, TEMP_SUBDIR), {
      recursive: true,
    });
    this.debug(
      "Created sandbox %s from %s",
      this.sandboxPath,
      this.fixturesDir,
    );

    this.copyFixture(input);

    if (!fs.existsSync(path.resolve(path.resolve(this.sandboxPath, ".qlty")))) {
      fs.mkdirSync(path.resolve(this.sandboxPath, ".qlty"), {});
    }

    fs.writeFileSync(
      path.resolve(this.sandboxPath, ".gitignore"),
      this.getGitIgnoreContents(),
    );

    const gitDriver = git.simpleGit(this.sandboxPath);
    await gitDriver
      .init({ "--initial-branch": "main" })
      .add(".")
      .addConfig("user.name", "User")
      .addConfig("user.email", "user@example.com")
      .addConfig("commit.gpgsign", "false")
      .addConfig("core.autocrlf", "input")
      .commit("first commit");

    await this.runQlty(["--help"]);

    const qltyTomlPath = path.resolve(this.sandboxPath, ".qlty", "qlty.toml");
    const qltyTomlExists = fs.existsSync(qltyTomlPath);
    if (!qltyTomlExists) {
      fs.writeFileSync(qltyTomlPath, this.qltyTomlConfigVersion());
    }
    fs.appendFileSync(qltyTomlPath, this.qltyTomlSource());
    if (!qltyTomlExists) {
      const linterVersion = OPTIONS.linterVersion
        ? OPTIONS.linterVersion
        : this.linterVersion;

      await this.runQltyCmd(
        `plugins enable ${this.linterName}=${linterVersion}`,
      );
    }

    await this.installTools();
  }

  async installTools() {
    const args = `check --all --no-cache --no-progress --install-only --filter=${this.linterName}`;
    let lastError: unknown;

    for (let attempt = 1; attempt <= INSTALL_ATTEMPTS; attempt++) {
      this.debug(
        "Installing tools for %s@%s (attempt %d of %d)",
        this.linterName,
        this.linterVersion,
        attempt,
        INSTALL_ATTEMPTS,
      );

      try {
        const result = await this.runQltyCmdWithTimeout(
          args,
          { env: this.checkEnv() },
          INSTALL_ATTEMPT_TIMEOUT_MS,
        );
        this.debug("Install attempt %d succeeded\n%s", attempt, result.stderr);
        return;
      } catch (error) {
        lastError = error;
        const err = error as {
          timedOut?: boolean;
          code?: unknown;
          stderr?: string;
        };
        const reason = err.timedOut
          ? `timed out after ${INSTALL_ATTEMPT_TIMEOUT_MS} ms`
          : `exited with ${err.code}`;
        this.debug(
          "Install attempt %d %s\n%s",
          attempt,
          reason,
          err.stderr ?? "",
        );

        if (attempt < INSTALL_ATTEMPTS) {
          await new Promise((resolve) =>
            setTimeout(resolve, INSTALL_RETRY_DELAY_MS * attempt),
          );
        }
      }
    }

    const message =
      lastError instanceof Error ? lastError.message : String(lastError);
    throw new Error(
      `Installing tools for ${this.linterName}@${this.linterVersion} failed after ${INSTALL_ATTEMPTS} attempts: ${message}`,
    );
  }

  tearDown() {
    if (this.sandboxPath && !OPTIONS.sandboxDebug) {
      this.debug("Cleaning up %s", this.sandboxPath);
      fs.rmSync(this.sandboxPath, { recursive: true });
    } else {
      this.debug("Leaving sandbox %s", this.sandboxPath);
    }
  }

  testTargets(): string[] {
    return fs
      .readdirSync(this.fixturesDir)
      .sort()
      .filter(
        (target) => !target.includes(SNAPSHOTS_DIR) && !target.startsWith("."),
      );
  }

  getLatestSnapshot(prefix: string): string | undefined {
    const snapshotsDir = path.join(this.fixturesDir, SNAPSHOTS_DIR);
    const files = fs.readdirSync(snapshotsDir);

    const regex = new RegExp(`^${prefix}_v(\\d+\\.\\d+\\.\\d+)\\.shot$`);
    let latestVersion: string | undefined;
    let latestFile: string | undefined;

    for (const file of files) {
      const match = file.match(regex);
      if (match) {
        const version = match[1];
        if (!latestVersion || semver.gt(version, latestVersion)) {
          latestVersion = version;
          latestFile = file;
        }
      }
    }

    return latestFile ? path.join(snapshotsDir, latestFile) : undefined;
  }

  snapshotPath(prefix: string): string {
    if (OPTIONS.compareLatestSnapshots) {
      const knownGoodSnapshot = this.getLatestSnapshot(prefix);

      if (knownGoodSnapshot) {
        return knownGoodSnapshot;
      } else {
        throw new Error(
          `No snapshots found for prefix: ${prefix} in ${this.fixturesDir} snapshots directory`,
        );
      }
    }

    const snapshotName = `${prefix}_v${this.linterVersion}.shot`;
    return path.resolve(this.fixturesDir, SNAPSHOTS_DIR, snapshotName);
  }

  async runCheck() {
    const fullArgs = `check --all --json --no-fail --no-cache --no-progress --filter=${this.linterName}`;

    let output = { stdout: "", stderr: "" };
    let exitCode = 0;
    try {
      output = await this.runQltyCmd(fullArgs, { env: this.checkEnv() });
    } catch (error) {
      const err = error as {
        code: number;
        stdout?: string;
        stderr?: string;
      };
      output = { stdout: err.stdout ?? "", stderr: err.stderr ?? "" };
      exitCode = err.code;
    }

    let outputJson = [];
    try {
      outputJson = JSON.parse(output.stdout);
    } catch {
      /* empty */
    }

    return this.parseRunResult({
      exitCode,
      outputJson,
      ...output,
    });
  }

  checkEnv() {
    return {
      ...executionEnv(this.sandboxPath ?? ""),
      QLTY_LOG_STDERR: "1",
      QLTY_LOG: process.env.QLTY_LOG ?? "debug",
    };
  }

  async runQltyCmd(
    argStr: string,
    execOptions?: ExecOptions,
  ): Promise<{ stdout: string; stderr: string }> {
    this.debug("Running qlty %s", argStr);
    return await this.runQlty(
      argStr.split(" ").filter((arg) => arg.length > 0),
      execOptions,
    );
  }

  async runQltyCmdWithTimeout(
    argStr: string,
    execOptions: ExecOptions,
    timeoutMs: number,
  ): Promise<{ stdout: string; stderr: string }> {
    this.debug("Running qlty %s", argStr);
    const [file, args, options] = this.buildExecArgs(
      argStr.split(" "),
      execOptions,
    );

    // execFile does not forward `detached` to spawn, so spawn is used
    // directly. A detached child leads its own process group on POSIX, which
    // lets the whole group be killed. Windows uses taskkill /T instead.
    return new Promise((resolve, reject) => {
      const child = spawn(file, args, {
        ...options,
        detached: process.platform !== "win32",
        stdio: ["ignore", "pipe", "pipe"],
      });

      let stdout = "";
      let stderr = "";
      child.stdout.on("data", (chunk) => (stdout += chunk));
      child.stderr.on("data", (chunk) => (stderr += chunk));

      let timedOut = false;
      const timer = setTimeout(() => {
        timedOut = true;
        void killProcessTree(child);
      }, timeoutMs);

      child.on("error", (error) => {
        clearTimeout(timer);
        reject(Object.assign(error, { stdout, stderr, timedOut }));
      });

      child.on("close", (code, signal) => {
        clearTimeout(timer);
        if (code === 0 && !timedOut) {
          resolve({ stdout, stderr });
          return;
        }

        const error = new Error(
          `Command failed: ${file} ${args.join(" ")}\n${stderr}`,
        );
        reject(
          Object.assign(error, { code, signal, stdout, stderr, timedOut }),
        );
      });
    });
  }

  async runQlty(
    args: string[],
    execOptions?: ExecOptions,
  ): Promise<{ stdout: string; stderr: string }> {
    return await execFilePromise(...this.buildExecArgs(args, execOptions));
  }

  buildExecArgs(
    args: string[],
    execOptions?: ExecOptions,
  ): [string, string[], ExecOptions] {
    return [
      "qlty",
      args.filter((arg) => arg.length > 0),
      {
        cwd: this.sandboxPath,
        ...execOptions,
        windowsHide: true,
      },
    ];
  }

  parseRunResult(runResult: {
    stdout: string;
    stderr: string;
    exitCode: number;
    outputJson: Issue[];
  }) {
    return {
      success: [0].includes(runResult.exitCode),
      runResult,
      deterministicResults: this.tryParseDeterministicResults(
        this.sandboxPath,
        runResult.outputJson,
      ),
    };
  }

  tryParseDeterministicResults(sandboxPath: string, outputJson: Issue[]) {
    // return function to lazy evaluate sorting and skip if not needed
    return () => {
      if (!outputJson) {
        return undefined;
      }

      outputJson.sort((a, b) => {
        if (a.tool < b.tool) {
          return -1;
        }
        if (a.tool > b.tool) {
          return 1;
        }
        if (a.ruleKey < b.ruleKey) {
          return -1;
        }
        if (a.ruleKey > b.ruleKey) {
          return 1;
        }
        if (a.path < b.path) {
          return -1;
        }
        if (a.path > b.path) {
          return 1;
        }
        if (a.message < b.message) {
          return -1;
        }
        if (a.message > b.message) {
          return 1;
        }
        return 0;
      });

      // make results deterministic by removing the sandbox path
      outputJson.forEach((issue: Issue) => {
        if (issue.message.includes(sandboxPath)) {
          issue.message = issue.message.replace(sandboxPath, "");
        }
      });

      return {
        issues: outputJson,
      };
    };
  }

  qltyTomlConfigVersion() {
    return `config_version = "0"\n`;
  }

  qltyTomlSource() {
    return `[[source]]
name = "default"
default = true
`;
  }

  getGitIgnoreContents(): string {
    return `.qlty/logs/
.qlty/out/
.qlty/tmp/
`;
  }
}
