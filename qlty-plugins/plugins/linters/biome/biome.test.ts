import * as fs from "node:fs";
import * as path from "node:path";
import { linterCheckTest } from "tests";
import { QltyDriver, SETUP_TIMEOUT_MS } from "tests/driver";
import { getKnownGoodVersion } from "tests/runLinterTest";

linterCheckTest("biome", __dirname);

describe("linter=biome format errors", () => {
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
      '{ "files": { "unknownKey": true } }\n',
    );
  }, SETUP_TIMEOUT_MS);

  afterAll(() => {
    driver.tearDown();
  });

  test("fails the check when biome rejects its config", async () => {
    const result = await driver.runCheck();

    expect(result.success).toBe(false);
    expect(result.runResult.stderr).toContain(
      "Biome exited because the configuration resulted in errors",
    );
  });
});
