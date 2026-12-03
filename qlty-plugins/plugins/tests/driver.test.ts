import * as fs from "fs";
import path from "path";
import FastGlob from "fast-glob";
import { QltyDriver, REPO_ROOT } from "./driver";

describe("fixture materialization", () => {
  let driver: QltyDriver;

  afterEach(() => {
    driver.tearDown();
  });

  test("restores nested manifests without changing the stored fixture", () => {
    driver = new QltyDriver("clippy", "1.85.0");
    driver.copyFixture("nested_workspace.in");

    expect(
      fs.readFileSync(path.join(driver.sandboxPath, "Cargo.toml"), "utf8"),
    ).toBe('[workspace]\nmembers = ["crates/probe"]\nresolver = "2"\n');
    expect(
      fs.readFileSync(
        path.join(driver.sandboxPath, "crates/probe/Cargo.toml"),
        "utf8",
      ),
    ).toBe(
      '[package]\nname = "probe"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\n',
    );
    expect(fs.existsSync(path.join(driver.sandboxPath, "Cargo.lock"))).toBe(
      true,
    );
    expect(
      FastGlob.sync("**/*.fixture", { cwd: driver.sandboxPath, dot: true }),
    ).toEqual([]);
    expect(
      fs.existsSync(
        path.join(driver.fixturesDir, "nested_workspace.in/Cargo.toml.fixture"),
      ),
    ).toBe(true);
    expect(
      fs.existsSync(
        path.join(driver.fixturesDir, "nested_workspace.in/Cargo.toml"),
      ),
    ).toBe(false);
  });

  test("restores shared manifests while selecting a single input", () => {
    driver = new QltyDriver("golangci-lint", "1.59.0");
    driver.copyFixture("basic.in.go");

    expect(
      fs.readFileSync(path.join(driver.sandboxPath, "go.mod"), "utf8"),
    ).toBe("module golangcilint_linter_test\n\ngo 1.18\n");
    expect(fs.existsSync(path.join(driver.sandboxPath, "basic.in.go"))).toBe(
      true,
    );
    expect(
      fs.existsSync(path.join(driver.sandboxPath, "unused_func.in.go")),
    ).toBe(false);
    expect(fs.existsSync(path.join(driver.sandboxPath, "basic_new.in"))).toBe(
      false,
    );
    expect(
      FastGlob.sync("**/*.{fixture,shot}", {
        cwd: driver.sandboxPath,
        dot: true,
      }),
    ).toEqual([]);
  });

  test("rejects a restored filename that would overwrite another file", () => {
    driver = new QltyDriver("clippy", "1.85.0");
    fs.writeFileSync(path.join(driver.sandboxPath, "Cargo.toml"), "existing");

    expect(() => driver.copyFixture("nested_workspace.in")).toThrow(
      "Fixture would overwrite",
    );
    expect(
      fs.readFileSync(path.join(driver.sandboxPath, "Cargo.toml"), "utf8"),
    ).toBe("existing");
  });
});

test("stores dependency manifests with a .fixture suffix", () => {
  expect(
    FastGlob.sync(
      [
        "linters/*/fixtures/**/{Cargo.toml,Cargo.lock}",
        "linters/*/fixtures/**/{package.json,package-lock.json,npm-shrinkwrap.json,yarn.lock,pnpm-lock.yaml}",
        "linters/*/fixtures/**/{Gemfile,Gemfile.lock,*.gemspec}",
        "linters/*/fixtures/**/{go.mod,go.sum}",
        "linters/*/fixtures/**/{requirements*.txt,Pipfile,Pipfile.lock,pyproject.toml,poetry.lock,uv.lock,setup.py}",
        "linters/*/fixtures/**/{composer.json,composer.lock}",
      ],
      { cwd: REPO_ROOT, dot: true },
    ),
  ).toEqual([]);
});
