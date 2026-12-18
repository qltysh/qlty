import * as fs from "node:fs";
import * as path from "node:path";
import { linterCheckTest } from "tests";
import { QltyDriver, SETUP_TIMEOUT_MS } from "tests/driver";
import { getKnownGoodVersion } from "tests/runLinterTest";

linterCheckTest("biome", __dirname);

describe("linter=biome format with vcs.useIgnoreFile", () => {
  const driver = new QltyDriver(
    "biome",
    getKnownGoodVersion(__dirname, "biome"),
  );

  beforeAll(async () => {
    await driver.setUp("basic.in.ts");
    const qltyToml = path.join(driver.sandboxPath, ".qlty", "qlty.toml");
    fs.appendFileSync(qltyToml, 'drivers = ["format"]\n');
    fs.writeFileSync(
      path.join(driver.sandboxPath, "biome.json"),
      '{ "vcs": { "enabled": true, "clientKind": "git", "useIgnoreFile": true } }\n',
    );
  }, SETUP_TIMEOUT_MS);

  afterAll(() => {
    driver.tearDown();
  });

  test("passes the check", async () => {
    const result = await driver.runCheck();

    expect(result.success).toBe(true);
  });
});
