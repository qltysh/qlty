# Changelog

## v0.683.0 (2026-12-28)

### New

- Add `QLTY_INSTALL_SOURCE` to the install scripts to report which page or plugin an install came from (#3136)
- Report the coding agent, loaded config, `qlty init` result and fixed issue counts in usage telemetry (#3137)
- Report each plugin's results from `qlty check` and `qlty fmt` in usage telemetry (#3138)
- Send a random install ID, saved in `~/.qlty/install_id`, with usage telemetry. Set `QLTY_TELEMETRY=off` to turn off all telemetry (#3139)
- Report whether a command runs in a container, and which CI service runs it, in usage telemetry (#3141)

### Fixed

- Send an error category instead of the error message in usage telemetry, and send no command errors with `QLTY_TELEMETRY=errors` (#3137)
- Honor `QLTY_TELEMETRY` in the `install.sh` and `install.ps1` install scripts (#3136)
- Finish installing with `install.sh` when its usage event can't be sent (#3136)
- Report an error instead of crashing when `HOME` is not set (#3139)

## v0.682.1 (2026-12-18)

### Fixed

- Fix `qlty check` and `qlty fmt` failing with "Error occurred while running biome" on valid Biome configs, such as with Biome 2.0 or 2.1 or `vcs.useIgnoreFile: true`. A `biome.json` that Biome rejects passes silently again (#3131)
- Refresh cached `qlty check` results when a source's exported config file changes (#3129)

## v0.682.0 (2026-12-17)

### New

- Use the project's Qlty Cloud analysis config for everyone logged in with `qlty auth login`, and add a global `--no-cloud-config` flag and `QLTY_NO_CLOUD_CONFIG` variable to use `.qlty/qlty.toml` instead (#3102)
- Show `qlty auth` in `--help`, and read a piped token with `qlty auth login --token -` (#3102)

### Improved

- Use a Qlty Cloud config only when every setting in it is on a safe list, and otherwise name the blocked settings and use `.qlty/qlty.toml` (#3113)
- Say when the Qlty Cloud config makes `.qlty/qlty.toml` unused after commands that edit it, such as `qlty plugins enable` (#3107)
- Plugin drivers can set `error_messages`, text that fails a run when it appears in the tool's output even though the tool exited with a success code (#3117)

### Changed

- Update osv-scanner to 2.7.1. Since 2.4.0, osv-scanner doesn't report Go standard library vulnerabilities from the `go` directive in `go.mod`, which sets the minimum Go version rather than the one a project builds with. To report them again, add `ScanGoModVersion = true` to an `osv-scanner.toml` in the same directory as `go.mod` (#3123)

### Fixed

- Report an error when Biome rejects its config while formatting, such as a `biome.json` with a key Biome doesn't know. `qlty check` and `qlty fmt` treated the failure as success before, so formatting issues were missing. A file Biome can't parse still doesn't fail the format run, and the lint driver reports it (#3117)
- Fix osv-scanner failing with `unknown field "source"` on lockfiles with packages that have Erlang Ecosystem Foundation advisories, such as most Elixir `mix.lock` files and `yarn.lock` or `pnpm-lock.yaml` files that include `phoenix`. osv-scanner 2.3.0 can't read a field that osv.dev now returns, and 2.7.1 can (#3123)
- Fix `qlty auth login --token` refusing Qlty Cloud API tokens with "Token is invalid"; it now checks the token with Qlty Cloud (#3106)
- Apply a shared source's config, such as `[coverage] ignores`, in `qlty coverage publish` from the cached copy when the source can't be fetched (#3121)
- Place an exported config file in the subdirectory the plugin reads it from, such as actionlint's `.github/actionlint.yaml` (#3122)
- Apply `exported_config_paths` to every plugin in a source, including plugins defined after one without them (#3119)

### Security

- Update `rustls`, `tar`, `ring` and `rand` to patched releases (#3110)

## v0.681.0 (2026-12-14)

### New

- Use the project's Qlty Cloud analysis config in `qlty check`, `qlty fmt` and other analysis commands when `QLTY_CONNECTED_MODE=1` is set after `qlty auth login`, including in repositories without a `.qlty/qlty.toml` (#3095, #3096, #3097)

### Improved

- Write `.qlty/.gitignore` when `qlty init --dry-run` or an interrupted `qlty init` creates `.qlty/`, keeping its caches out of `git status` (#3096)

### Fixed

- Download a dated Rust nightly or beta pinned under `[runtimes.enabled]`, such as `rust = "nightly-2026-11-01"`, from its date directory on static.rust-lang.org. The install failed with a 404 before (#3080)

### Security

- Check `terraform` plugin downloads against SHA-256 checksums pinned in the plugin definition, and refuse a download that doesn't match. The checksums come from HashiCorp's signed checksum files and cover every Terraform version Qlty has used as its default and a few others in common use. Qlty also refuses to install a Terraform version with no pinned checksum, and the error lists the versions it can verify: use one of those, or set `allow_unverified_download = true` on the plugin's `[[plugin]]` entry in `qlty.toml` to install it unverified. That setting covers every `[[plugin]]` entry for the same plugin and version. A Terraform version that's already installed keeps working and isn't downloaded or checked again. Plugin definitions can pin checksums for their own downloads under `[plugins.downloads.<name>.sha256."<version>"]`, keyed by platform such as `linux_x86_64` (#3098)

## v0.680.0 (2026-12-09)

### Fixed

- Turn off AI fixes in `qlty check --ai` and `qlty build --ai` when no Qlty Cloud token is available, and stop requesting them once Qlty Cloud rejects the token (#3090)
- Show why the hidden `qlty auth whoami` command couldn't get a token, and let `qlty auth logout` succeed when no login is saved (#3089)
- Update `zip` to 9.0.5 to fix security vulnerabilities in extracting downloaded tool archives (#3092)

## v0.679.0 (2026-12-08)

### Improved

- Record `QLTY_CONFIG_GENERATED` in the analysis metadata from the hidden `qlty build` command (#3085)

## v0.678.0 (2026-12-07)

### Improved

- Log in through a one-time code exchanged with PKCE in the hidden `qlty auth login` command (#3082)

## v0.677.0 (2026-12-02)

### Fixed

- Run the `biome` format driver for Biome 2 from the directory of each file's outermost Biome config, which failed with `Found a nested root configuration, but there's already a root configuration` (#3072)
- Report `clippy` issues in Cargo workspace members nested more than one directory below the workspace root, such as `crates/*`, which may surface existing issues for the first time (#3067)

## v0.676.0 (2026-12-01)

### Fixed

- Run the `biome` lint driver for Biome 2 from the directory of each file's outermost Biome config, so repositories with Biome configs only in subdirectories no longer fail with `EOF while parsing a value at line 1 column 0`. For Biome 1.x, change a lint driver override keyed on `version_matcher = "<2.4.0"` to `"<2.0.0"` (#3035)

## v0.675.0 (2026-11-30)

### Fixed

- Install Ruby 3.3.14 on macOS when the home directory path is long, which failed with `Failed to run install_name_tool` (#3049)
- Trim whitespace from `QLTY_GITHUB_TOKEN` and from the token given to `qlty auth login --token` (#3047)
- Keep the saved auth token when Qlty Cloud is unreachable, and clear it only when Qlty Cloud rejects it (#3047)
- Report a usage error instead of panicking on a command-line argument that isn't valid UTF-8 (#3047)

### Security

- Default the managed Java runtime to Temurin 25.0.5.1+2, which fixes CVE-2026-114938 ("Java4Shell"), an out-of-bounds write in the JVM's Base64 decoder on x86-64 CPUs with AVX-512 VBMI. Java-based plugins (checkstyle, google-java-format, ktlint, pmd, and radarlint and its language plugins such as radarlint-java and radarlint-kotlin) install it on their next run, with no cache clearing needed. The old JDK stays unused under `~/.qlty/cache/tools/java/`: delete the folders there whose names start with `25.0.5+8-`. A Java pin under `[runtimes.enabled]` in `qlty.toml` overrides that default, and `qlty config show` lists it: if you pin Java 17, 21 or 25, move the pin to a fixed build (17.0.21.1, 21.0.13.1 or 25.0.5.1, which Temurin publishes as `java = "17.0.21.1+2"`, `"21.0.13.1+2"` and `"25.0.5.1+2"`) or remove it. Pins of other Java lines don't get this fix; remove them. If you pinned `java = "22.0.1+8"` because of radarlint-kotlin 2.0.0 or earlier or google-java-format 1.26.0 or earlier, upgrade those plugins to radarlint-kotlin 2.1.0 and google-java-format 1.27.0 or later before you remove the pin, because the old versions don't work on Java 25. The version check now reads four-part Java versions such as `25.0.5.1+2` in full (#3046)
- Redact secrets from the stored output of the `gitleaks` and `trufflehog` plugins; set `QLTY_INSECURE_DISABLE_SECRET_REDACTION=1` to keep them for local debugging (#3043)
- Leave the `origin` URL, which can contain a credential, out of the logged error when Qlty can't read the repository name from it (#3047)

## v0.674.0 (2026-11-24)

### New

- Add an opt-in `QLTY_FEATURE_RUBY_LOCK_FILE` plugin `environment` flag that installs the `Gemfile.lock` versions for Ruby plugins with `package_filters` (#3045)

### Fixed

- Prefix relative replacement paths in suggestions with the subdirectory a plugin runs from, and write them with forward slashes (#3041)

### Security

- Check for an older Ruby after upgrading to v0.673.0 or later, which runs Ruby plugins on Ruby 3.3.14 by default on Linux and macOS (#3039) and so fixes CVE-2026-132825 ("Ruby2Shell"). On Linux and macOS, a Ruby pin under `[runtimes.enabled]` in `qlty.toml` or in a plugin source overrides that default, and `qlty config show` lists it: remove the pin, or move it to 3.3.14, 3.4.13 or 4.0.10. If the pin comes from a plugin source, set one of those versions in your own `qlty.toml`, which overrides the source, and remove it once you update `[[source]]` to a release with a fixed pin. On Windows, Qlty ignores pins and runs the Ruby on your `PATH`: update it to 3.3.14, 3.4.13, 4.0.10 or later, and if that moves it to another line (for example 3.3 to 3.4 or 4.0), delete your Ruby plugins' folders under `~/.qlty/cache/tools/`, such as `rubocop`, so they reinstall. On Linux and macOS, `qlty cache clean` does not remove Rubies Qlty no longer uses: delete the folders under `~/.qlty/cache/tools/ruby/` whose names start with an older version, such as `3.3.7-` (#3042)

## v0.673.0 (2026-11-23)

### Fixed

- Upgrade the default Ruby runtime to 3.3.14 to fix CVE-2026-132825 and the other November 2026 Ruby security advisories (#3039)
- Reinstall Ruby plugins when the Ruby version changes on platforms that build Ruby from source (#3039)

## v0.672.0 (2026-11-19)

### Fixed

- Accept only archives attested by `build.yml` on `main` in `qlty upgrade --verify-attestations` (#3032)
- Update libgit2 to 1.9.7 to fix its July and August 2026 security advisories (#3029)

## v0.671.0 (2026-11-17)

### Fixed

- Refresh cached `zizmor` results when `.github/workflows/actions.lock` changes (#3027)
- Refresh cached results when a plugin's `affects_cache` files change while running `qlty check` from a subdirectory (#3027)

## v0.670.0 (2026-11-17)

### Improved

- Upgrade the `zizmor` plugin to 1.32.0, which counts actions locked in `.github/workflows/actions.lock` as pinned (#3022)

### Fixed

- Reinstall a Node `package_file` tool when its `package-lock.json` changes (#3010)

### Security

- Log the PHP version and package revision that Qlty Cloud runner images run. Their PHP has the fix for CVE-2026-109618 and CVE-2026-109619: 8.2.35, 8.3.36, 8.4.27 and 8.5.12, and for PHP 8.1, which has no upstream fix, package 8.1.34-9, which backports it (#3014)

## v0.669.0 (2026-11-13)

### New

- Add `qlty coverage skip`, which tells Qlty Cloud that coverage for a `--tag` was intentionally not run on the current commit so its statuses can pass, with an optional `--reason` (#3016)

## v0.668.0 (2026-11-06)

### Fixed

- Install block-form `source` blocks in a Ruby plugin's `package_file`, so Gemfiles with commercial gem sources like Sidekiq Pro no longer fail with `syntax error, unexpected 'end'` (#3003)
- Reinstall a Ruby `package_file` tool when its plugin `environment` entries change, so a newly added `BUNDLE_<HOST>` credential takes effect instead of failing with `Bundler::GemNotFound` (#3005)
- Send `QLTY_GITHUB_TOKEN` only on direct requests to `api.github.com`, not to `github-proxy.qlty.sh` (#2989)

## v0.667.0 (2026-11-03)

### Fixed

- Keep Composer's cache path independent of the PHP version, so the shared Composer PHAR stays at a stable path across PHP runtimes and prepare scripts that reference it keep working (#2994)

## v0.666.0 (2026-11-03)

### New

- Select the PHP runtime baked into Qlty Cloud runner images for PHP plugins and Composer, supporting PHP 8.1 through 8.5 with 8.3 as the default (#2988)

### Fixed

- Format Rust files with their Cargo package's `edition`, so `rustfmt` no longer fails to parse 2018+ syntax such as `async fn` (#2992)
- Run `rustfmt` on only the targeted files, so `qlty fmt` and diff runs no longer fail when a changed file declares a module whose file is not also checked (#2991)
- Apply the nearest `.tflint.hcl` config to Terraform in subdirectories without their own config, so `tflint` no longer misses configured rulesets (#2932)
- Stop reinstalling every PHP plugin when the pinned Composer version changes (#2986)

## v0.665.0 (2026-10-29)

### Security

- Upgrade the pinned Composer to 2.11.0, which drops the compromised eMudhra certificate root from its bundled CA list and rejects the compromised intermediates even when the system store trusts their roots. Each machine installs Composer 2.11.0 and reinstalls its PHP plugins on the next run (#2984)

## Notice: PHP plugins reinstall once (2026-10-29)

From v0.665.0, the first run that uses a PHP plugin reinstalls every PHP plugin, with no cache clearing needed. PHP plugins don't run Composer, so a new Composer alone wouldn't need a reinstall. This one does because of the plugin code already on disk. An earlier Composer downloaded that code, and it could have accepted a connection that presented the compromised eMudhra certificates. Reinstalling downloads the code again through Composer 2.11.0, which rejects them.

- **The first run needs network access.** It downloads Composer from getcomposer.org and the plugins from Packagist. On a machine that can't reach them, PHP plugins fail to install until it can.

## v0.664.0 (2026-10-29)

### Security

- Default the managed Java runtime to Temurin 25.0.5+8, which rejects the compromised eMudhra intermediate certificate authorities that the previous default still trusted. `radarlint-kotlin` moves to 2.1.0 so Kotlin analysis keeps working on Java 25. See GHSA-f55x-97q4-pfrc (#2977)

## Notice: Java plugins run on Java 25 (2026-10-29)

From v0.664.0, Java-based plugins run on Temurin 25.0.5+8 unless `qlty.toml` pins a Java version under `[runtimes.enabled]`. If you added the interim `java = "25.0.5+8"` pin from GHSA-f55x-97q4-pfrc, you can remove it.

- **More Kotlin issues.** radarlint-kotlin 2.1.0 bundles a newer SonarSource Kotlin analyzer that resolves types and parses newer Kotlin syntax, so it reports more issues than 2.0.0. In our tests on open source projects, Kotlin issue counts rose by 4% to 15%. `kotlin:S1128`, `kotlin:S1862` and `kotlin:S6619` report some false positives. To turn a rule off, add a line such as `radarlint.rules.kotlin.S1128=false` to `radarlint.properties`.
- **Pinned plugin versions that fail on Java 25.** radarlint-kotlin 2.0.0 and earlier analyze nothing and report no error, so upgrade to 2.1.0. google-java-format 1.26.0 and earlier crash, so upgrade to 1.27.0 or later. If you can't upgrade yet, pin `java = "22.0.1+8"` under `[runtimes.enabled]`, and remove the pin once you upgrade, because Java 22 still trusts the compromised certificate authorities.

## v0.663.0 (2026-10-28)

### Improved

- Describe what `--verify-attestations` needs and does in `qlty upgrade --help` (#2971)

### Fixed

- Count cached files so `qlty check` diff runs no longer report `No modified files for checks were found on your branch` when every changed file's results come from the cache (#2354)
- Repair `qlty upgrade` on Windows launched from PowerShell 7, which could report success without replacing the binary (#2973)
- Pin Composer and key PHP plugins on it and the system PHP version, so PHP plugins reinstall after a CLI upgrade or a PHP minor-version change. PHP plugins now need PHP 7.2.5 or later, which Composer 2.10.3 requires. A PHP plugin pinned in `qlty.toml` to a version with a known security advisory no longer installs; move it to a newer version (#2974)
- Log only the variable names, not their values, when a tool's version check fails (#2979)

## v0.662.0 (2026-10-22)

### Fixed

- Stop `qlty upgrade --verify-attestations` and report an error when attestations cannot be verified, such as when `gh` is missing, older than 2.67.0, or not signed in, instead of upgrading as if verification had passed (#2962)

## v0.661.0 (2026-10-22)

### Security

- Bump the managed Node runtime to 22.23.4, which blocks the compromised eMudhra certificates and fixes the October 2026 Node security releases, including a Brotli out-of-bounds write (CVE-2026-111497) that allows remote code execution (#2960)
- Bump the managed Python runtime to 3.11.17 so Python plugin installs (such as `ruff`, `black`, and `semgrep`) use pip 26.2.2, which rejects the compromised eMudhra certificate authorities (#2964)
- Reject credentials sent over plain HTTP to non-local hosts and stop following HTTP redirects in the `qlty-slop-one` LLM client (#2963)

## v0.660.0 (2026-10-21)

### Security

- Stop trusting the compromised eMudhra intermediate certificate authorities. HTTPS downloads, Qlty Cloud requests and crash reports now reject their certificates on every platform (#2958)
- On Linux, Git-based plugin sources (`repository =` in `qlty.toml`) are verified against the system CA bundle. Install your distribution's latest `ca-certificates` update, including updates from its security repository. On Alpine, upgrade `ca-certificates-bundle`, which is the package stock images ship.
- On macOS and Windows, qlty uses the operating system's certificate checks. Install current OS updates.

### Fixed

- Report issues from Biome instead of failing with `missing field 'location'` when a diagnostic has no location, such as a file over Biome's `files.maxSize` (#2956)

## v0.659.0 (2026-10-20)

### Fixed

- Emit valid SARIF 2.1.0 from `qlty check --sarif` and `qlty smells --sarif` so GitHub's `upload-sarif` accepts the output without jq workarounds (#2954)

## v0.658.0 (2026-10-20)

### Fixed

- Scan Gradle's `gradle/verification-metadata.xml` with the `osv-scanner` plugin so Gradle projects that use dependency verification without lockfiles are checked for vulnerabilities (#2951) — thanks @dkowis!

## v0.657.0 (2026-10-16)

### Improved

- Show the `--trigger` flag in `qlty check --help` (it was previously hidden) and describe it in `qlty fmt --help`. (#2943)

## v0.656.0 (2026-10-16)

- Add a hidden `qlty cli-reference` command that prints the CLI command tree as JSON

## v0.655.0 (2026-10-16)

### Fixed

- Pass the repository's `.gitleaks.toml` to gitleaks with `--config` so allowlists and custom rules are honored instead of silently ignored (gitleaks only auto-discovers the config when `--source` is a directory, but qlty scans one file per invocation). Also add `.gitleaksignore` to the plugin's cache key so edits to it invalidate cached results, and drop the unrecognized `.gitleaks.config` config file name (#2919)
- Parse `note` as a level in `qlty.toml` triage and ignore config. `level_from_str` previously returned `Level::Unspecified` for `note`, so `[[triage]] set.level = "note"` left issues with no level, and `match.levels = ["note"]` (and `[[ignore]] levels = ["note"]`) failed to match note-level issues (#2922)

## v0.654.0 (2026-10-13)

### New

- Add a `--skip` flag to `qlty check` and `qlty fmt`, the counterpart to `--filter`: run every enabled plugin except the ones listed (for example `qlty check --skip eslint` or `qlty check --filter eslint,rubocop --skip rubocop`). A `plugin` entry removes the plugin entirely while a `plugin:rule` entry keeps it running and drops matching issues. An unknown name fails with `Plugin not found: <name>`, and skipping every enabled plugin fails with `All enabled plugins were skipped` (#2913)

### Fixed

- Run the prettier formatter from the staging root like every other formatter so the staged `.prettierignore` is honored, fixing ignored files still being reformatted. A prepare script links the tool install's `node_modules` into the staging root so bare plugin names in `.prettierrc` continue to resolve (#2916)

## Notice: CLI releases served over HTTPS only (2026-09-14)

CLI releases are now served over HTTPS only. Versions before v0.590.0 fetch the latest-release manifest over HTTP, so `qlty upgrade` and `qlty version` now fail on them with an error naming an `http://` URL. `qlty check`, `qlty fmt`, `qlty coverage publish`, and `qlty --version` are unaffected. To recover, run `qlty upgrade --version 0.644.0`, which skips the manifest lookup, or re-run the installer (`curl https://qlty.sh | sh` on macOS and Linux, `powershell -c "iwr https://qlty.sh | iex"` on Windows).

## v0.653.0 (2026-10-08)

### Improved

- Bump the semgrep and trufflehog plugins to semgrep 1.179.0 and trufflehog 3.97.4. This fixes fresh semgrep installs that began failing on 2026-10-08 with `ImportError: cannot import name 'eval_type_backport'` after pydantic 2.14.0 removed that function (#2910, #2907)

### Fixed

- Pin `qlty plugins upgrade <name>` (run without a version) to the plugin's validated `known_good_version` instead of the unvalidated `latest_version`, matching `qlty init`. When a plugin has no `known_good_version`, the command now fails with "No known good version for plugin" instead of reporting success without changing anything (#2909)

## v0.652.0 (2026-10-05)

### Fixed

- Require `qlty deinit` to run at the repository root like `qlty init`, instead of removing `.qlty` from the current directory. Run from a subdirectory it now fails with "This must be run at the root of a Git repository" rather than deleting a stray `sub/.qlty` while leaving the real configuration in place (#2904)
- Automatically prune stale `.qlty/out/invoke-*.yaml` and other cache files during `qlty check`, at most once every 24 hours, so invocation files no longer accumulate indefinitely (one repository had built up ~349k files / 1.6 GB). Pruning is best-effort, never clears the plugin cache, and does not run during `qlty build` or `qlty fmt` (#2886)

## v0.651.0 (2026-10-01)

### Fixed

- Create the repository library (including the plugin cache directory) even when running with `--no-cache`, so installing PHP tools such as PHPStan no longer fails on Windows with "PHP temp directory ... does not exist or is not writable to Composer" (#2875)

## v0.650.0 (2026-09-30)

### Fixed

- Give PHPStan its own temp directory per repository so concurrent runs on different PHPStan major versions no longer delete each other's cached DI containers, which caused `Unable to include ... Container_*.php` failures (#2873)
- Key PHP tool sandboxes on `composer.json` and `composer.lock` contents instead of just the tool name, so each repository runs against its own packages instead of whichever repository installed first (fixing stale coding standards, "Referenced sniff X does not exist", and phantom PHPStan findings). PHP tools are reinstalled once after upgrading (#2872)
- Lower the slop-one report's floating bar closer to the bottom of the page (#2869)

## v0.649.0 (2026-09-26)

### New

- Run `qlty slop-one` as a pre-push hook: it compares each changed file with its earlier version and blocks the push when a file's maintainability declines, printing a refactoring prompt a coding agent can act on. Adds `--upstream`, `--upstream-from-pre-push`, `--max-drop`, `--prompt`, and `--trigger` options, a `comparison` object in `--json` output, and `qlty githooks install --slop-one` to install the hook (#2867)

## v0.648.0 (2026-09-25)

### New

- Add `qlty slop-one`, which scores a source file's maintainability from 1 to 10 and builds a weekly and monthly trends report for a whole repository as a self-contained HTML file (#2861). Thanks to @fhwang for the contribution!

## v0.646.0 (2026-09-25)

### Improved

- Bump the hadolint, swiftlint, and terraform plugins to hadolint 2.15.1 (adding Dockerfile rules DL3063, DL3065, and DL3066), swiftlint 0.65.1, and terraform 1.16.0 (#2859)

## v0.645.0 (2026-09-23)

### New

- Expose `properties.threshold` and `properties.actual` on all eight maintainability smells in both native JSON and SARIF output, so consumers no longer need to parse messages for measurements and can read values beyond the configured threshold (#2851)

### Improved

- Compute repository cache state once per run instead of per invocation, making `qlty check` up to 4x faster on large repositories with per-file linters such as gitleaks (#2856)

### Fixed

- Exclude arithmetic, bitwise, and comparison operators from cyclomatic complexity, which previously inflated scores by counting non-branching operators as extra paths (#2852)
- Include active check filters in issue cache keys, preventing a filtered check from caching an empty result that a later unfiltered check would incorrectly reuse (#2837)

## v0.644.0 (2026-08-28)

### Fixed

- Bump redocly from 2.32.2 to 2.41.0, which patches CVE-2026-63325 (arbitrary code execution via Arazzo `$faker` expressions) and CVE-2026-63225 (path traversal in the `split` command) (#2847)
- Fix shfmt reporting unparseable shell files as clean; files it cannot parse now surface a plugin error instead of silently passing with zero findings (#2847)

## v0.643.0 (2026-08-22)

### New

- Add maintainability analysis for Elixir, including complexity metrics (cyclomatic, cognitive, function/class/field counts, LCOM4), structure smells, and duplication detection (#2843)

## v0.642.0 (2026-08-14)

### Fixed

- Bump PHP_CodeSniffer from 3.10.3 to 3.13.6, which patches GHSA-hmqg-cxww-wqhq and restores installs that Composer now blocks on the vulnerable pin (#2839)
- Bump haml-lint from 0.69.0 to 0.77.0, fixing a `Cannot handle Haml version` failure when fresh installs resolve Haml 7.3.x (#2839)

## v0.641.0 (2026-08-03)

### Improved

- Bump the eslint, oxlint, and prisma plugins to eslint 10, oxlint 1.x, and prisma 7 (#2825)

### Fixed

- Switch Biome >= 2.4 to the stable `rdjson` reporter, restoring lint results that were dropped when Biome 2.4 changed its unstable `json` reporter output (#2821)

## v0.640.0 (2026-07-28)

- Add a `pre-release` channel to the release promotion workflow, so new releases auto-promote to `pre-release` and promotion to `latest` becomes a deliberate step (#2832)

## v0.639.0 (2026-07-23)

### Fixed

- Honor `package-lock.json` when installing node-based linters from `package_file`, so the locked versions are respected instead of npm resolving the latest versions matching the `package.json` semver ranges (#2829)
- Honor `composer.lock` when installing PHP linters from `package_file`, so the locked versions are respected instead of `composer update` re-resolving to the latest matching versions (#2830)

## v0.638.0 (2026-07-22)

### Improved

- Bump the managed Node runtime from 21.7.3 to 22.23.1 LTS, so plugins that require even-numbered LTS Node lines (such as eslint 10, knip 6, oxlint 1.x, and prisma 7) install their native dependencies correctly (#2827)

## v0.637.0 (2026-07-21)

### Improved

- Merge a `[[plugins.definitions.X.drivers.Y.version]]` block in qlty.toml into a source's versioned driver entry with the same `version_matcher`, allowing per-version driver field overrides instead of being silently unreachable (#2823)

### Fixed

- Apply user-configured driver fields (such as `prepare_script`) to version-matched drivers for plugins with versioned drivers (eslint, stylelint, knip, golangci-lint, trufflehog, radarlint-\*), instead of silently discarding them at plan time (#2822)

## v0.636.0 (2026-07-17)

### Improved

- Classify npm `EUNSUPPORTEDPROTOCOL` failures caused by `workspace:`/`catalog:` dependencies with a clear message explaining that pnpm/yarn workspace protocols are not supported (#2819)
- Surface the full error cause chain in install error details so failures without command output (such as package-file staging errors) are no longer reported with empty details (#2819)

## v0.635.0 (2026-07-17)

### Improved

- Include the failing install command's captured output in build messages when a plugin install fails, instead of only a log file path (#2803)
- Classify npm install auth and not-found failures (`E401`/`E403`/`E404`) with actionable messages linking to the build secrets docs (#2816)
- Classify bundler and gem install auth and not-found failures with actionable messages (#2817)

## v0.634.0 (2026-07-15)

### Improved

- Update linter plugin versions, including a PMD bump that clears GHSA-8rr6-2qw5-pc7r (stored XSS in HTML renderers) (#2812)

### Fixed

- Pin TypeScript to 6.0.3 for Knip so it no longer crashes when npm resolves TypeScript 7.0 (#2811)

## v0.633.0 (2026-07-08)

### New

- Add `--selection` to `qlty coverage publish` and `qlty coverage complete` for uploads from a selective (subset) test run (#2802)

## v0.632.1 (2026-07-08)

### Fixed

- Recreate dangling `.qlty/out` and `.qlty/logs` symlinks after the cache is deleted (#2805)

## v0.632.0 (2026-07-01)

### New

- Add native CI detection for Harness CI to coverage uploads (#2799)

## v0.631.0 (2026-06-23)

### Fixed

- Scrub environment variable values from serialized invocation records (#2797)

## v0.630.0 (2026-05-08)

### Fixed

- Revert the Biome `--config-path` change from v0.629.0 (#2791)

## v0.629.0 (2026-05-07)

### Fixed

- Pass `--config-path` to Biome so configs in `.qlty/configs/` are honored (#2788)
- Pass `--config` to Knip so configs in `.qlty/configs/` are honored in nested-package layouts (#2789)

## v0.628.0 (2026-05-06)

### New

- Add VB.NET maintainability support (#2759)

### Fixed

- Pass `--force-exclusion` to RuboCop so `AllCops: Exclude` is respected (#2786)

## v0.627.0 (2026-05-05)

### New

- Add Scala maintainability support (#2778)

### Fixed

- Clamp line counters to file bounds to prevent overflow crashes during metrics analysis (#2777)

## v0.626.0 (2026-05-01)

### Fixed

- Handle `-1` line numbers in editorconfig-checker output so its issues are reported (#2773)

## v0.625.0 (2026-04-24)

### New

- Centralize config loading with `--skip-source-fetch` support, with graceful fallback in `qlty coverage publish` (#2766)

## v0.624.0 (2026-04-22)

### Fixed

- Revert the config loading centralization from v0.623.0 due to a `qlty coverage publish` regression (#2764)

## v0.623.0 (2026-04-20)

### New

- Centralize config loading with `--skip-source-fetch` support (#2762)

## v0.622.0 (2026-04-16)

### Fixed

- Resolve Stylelint `extends` and `plugins` against the tool install directory (#2757)
- Tag outbound TruffleHog verification calls with a `qlty` user-agent suffix (#2758)

## v0.621.0 (2026-04-15)

### New

- Add C and C++ language support (#2746)

### Fixed

- Update OpenAPI globs to support nested paths (#2750) — thanks @cussiol!

## v0.620.0 (2026-04-15)

### Fixed

- Detect branch on Travis CI push builds (#2753)

## v0.619.0 (2026-04-09)

### New

- Add `editorconfig-checker` plugin (#2747)
- Add `spectral` linter plugin (#2705) — thanks @cussiol!

### Fixed

- Fix off-by-one error in ast-grep parsing by converting 0-indexed line/column numbers to 1-indexed (#2738) — thanks @samwightt!

## v0.618.0 (2026-03-18)

### New

- Add golangci-lint format driver for v2+ (#2733)

### Changed

- Fetch sources before loading config in `coverage publish` (#2698). **Behavior change:** previously, `qlty coverage publish` would silently swallow errors when loading `qlty.toml` — including failures to fetch shared private sources — and continue. It now fails fast if `qlty.toml` is invalid or if private sources cannot be fetched. Most users should be unaffected, since an invalid `qlty.toml` is typically surfaced earlier by local or cloud `qlty check` runs. If you hit this, either fix the underlying configuration or source-fetch issue, or remove `qlty.toml` if it is not in use.

### Fixed

- Preserve Git auth state across credential callback invocations (#2734)
- Support literal targets in formatter rewrite diff (#2732)
- Skip unmatched driver versions instead of failing (#2730)

## v0.617.0 (2026-03-17)

### New

- Add client-side coverage summing before upload (#2722)

### Fixed

- Write duplication migration settings to both `identical_code` and `similar_code` (#2721)

## v0.616.0 (2026-03-05)

### Fixed

- Prevent deletion of pre-existing config files during cleanup (#2710)
- Return `None` when `invocation_directory` equals `target_root` (#2709)

## v0.615.0 (2026-03-02)

### Improved

- Bump Trivy to v0.69.2 (#2706)

### Fixed

- Remove `suggested` arg from Trivy drivers (#2707)

## v0.614.0 (2026-02-26)

### Fixed

- Include underlying error in symlink failure log messages (#2702)

## v0.613.0 (2026-02-14)

### New

- Add multi-release support for the Python runtime to enable 3.13+ (#2694)

## v0.612.0 (2026-02-11)

No changes. (Release was triggered by internal improvements.)

## v0.611.0 (2026-02-10)

### Fixed

- Update `haml-lint` to version 0.69.0 (#2678)

## v0.610.0 (2026-02-10)

### Fixed

- Isolate Composer cache per tool to prevent race conditions in PHP plugins (#2677)

## v0.609.0 (2026-02-06)

### New

- Add `--skip-source-fetch` flag to `fmt` command (#2672)

## v0.608.0 (2026-02-05)

### New

- Add `--skip-source-fetch` flag to `check` command (#2670)

## v0.607.0 (2026-02-05)

### New

- Add `qlty sources fetch` command (#2667)
- Verify SLSA provenance with the `gh` CLI during upgrade (#2547)
- Require HTTPS for all outgoing HTTP requests (#2517)

### Fixed

- Change `zizmor` suggested setting from config to targets (#2575)
- Disable `radarlint-js` auto-suggestion (#2574)
- Handle empty stdin in pre-push hook gracefully (#2548)

## v0.606.0 (2025-12-30)

### Improved

- Move temp data to `$HOME/.qlty/tmp` (#2516)

### Fixed

- Block auto-downgrades (#2515)

## v0.605.0 (2025-12-26)

### New

- Add Jenkins CI environment detection (#2613)

## v0.601.0 (2025-12-24)

### Fixed

- Use mypy JSON output for more consistent parsing (#2609)

## v0.596.0 (2025-12-17)

### Fixed

- Update Ripgrep parser to use plugin name for custom plugin support (#2585)

## v0.595.0 (2025-12-12)

### New

- Add support for Jacoco reports with group elements for multi-module projects (#2572)

## v0.594.0 (2025-12-10)

### New

- Add xccov-json coverage format parser for Apple's xccov JSON format (#2568)

## v0.593.0 (2025-12-04)

### New

- Add `--guess-java-src-dirs` flag to `coverage publish` for automatic Java/Kotlin source directory discovery (#2552)

### Fixed

- Handle JaCoCo reports with no packages (#2554)
- Add file path context to coverage parsing errors (#2553)

## v0.592.0 (2025-11-23)

### Improved

- Use cached GitHub API responses to reduce rate limit usage (#2522)

## v0.591.0 (2025-11-21)

### Improved

- Add Bitrise CI environment detection (#2519)

## v0.590.0 (2025-11-21)

### New

- Add attestations for installer scripts (#2514)

### Fixed

- Use HTTPS for URLs in code (#2513)
- Improve add-prefix path handling in coverage transformer (#2501)
- Support passing through env vars for NullTool (#2471)

## v0.589.0 (2025-11-15)

### Fixed

- Move to new Ruby mechanism (#2507)
- Allow lockfile issues for Brakeman (#2500)

## v0.586.0 (2025-10-28)

### Improved

- Add warnings on unexpected config attributes (#2464)

## v0.585.0 (2025-10-23)

### Fixed

- Fix broken URLs in error messages (#2472)
- Fix plugins enable behaviour interaction with suggested directive (#2465)

## v0.584.0 (2025-10-17)

No changes. (Release was triggered by internal improvements.)

## v0.583.0 (2025-10-16)

### Fixed

- Revert behavior introduced in 0.582.0 which inadvertently caused our TOML parsing to become more strict in certain cases (#2452)

## v0.582.0 (2025-10-16)

### New

- Add automatic path fixing for CI/CD environments when publishing coverage (#2338)

### Fixed

- Unify plugins enable and qlty init behaviour for package_file and filters (#2334)
- Warn on excluding config_file (#2446)

## v0.581.0 (2025-10-09)

### New

- Add install only flag to check command (#2426)
- Add support for engines in config migrate (#2439)

### Fixed

- Fix prettier success_codes configuration (#2428)
- Fix plugin configs not to include affects cache (#2427)

#### Notes

NB: There was no release version: 0.580.0

## v0.579.0 (2025-09-29)

### Fixed

- Ensure 'false' is not interpreted as a pull request number from BuildKite's environment (#2423)

## v0.578.0 (2025-09-26)

### New

- Ensure read important env vars for BuildKite for coverage publishing (#2415)

### Improved

- Reduce snippet size limits for storage and performance optimization (#2409)

## v0.577.0 (2025-09-25)

### Fixed

- Fix interaction of exported_config_paths and copy_configs_into_tool_install directives (#2402)

#### Notes

NB: There was no release versions: 0.575.0, 0.576.0

## v0.574.0 (2025-09-12)

### Improved

- Improve coverage publish output (#2378)

## v0.573.0 (2025-09-11)

### Improved

- Adjust plugin suggestions to prioritize commonly used tools (#2373)

### Fixed

- Remove `./` from beginning of `--add-prefix` in coverage command (#2376)

## v0.572.0 (2025-09-08)

### Fixed

- Improve error handling when retrieving commit metadata (#2371)

## v0.571.0 (2025-09-04)

### New

- Add `skip_errored_plugins` option to install command (#2366)

## v0.570.0 (2025-08-29)

### Fixed

- Escape special characters in file paths for glob matching (#2337)

## v0.569.0 (2025-08-27)

### New

- Add ktlint plugin (#2352)

## v0.568.0 (2025-08-22)

### Improved

- Add debug statements to jacoco parser (#2339)

## v0.567.0 (2025-08-20)

### New

- Support JACOCO_SOURCE_PATH environment variable for coverage resolution (#2332)

### Fixed

- Never check rustc version to avoid unneeded breakages (#2317)
- Ensure ZDOTDIR environment variable is properly set (#2315)

Thank you @mgnisia for your contribution!

## v0.566.0 (2025-08-15)

### New

- Support merge group detection on any CI provider listening to GitHub push events (#2320)

## v0.565.0 (2025-08-13)

### New

- Print formatter name when formatting (#2313)

### Fixed

- Prioritize explicitly stated version during merge (#2312)
- Merge enabled plugins by name and prefix (#2310)

## v0.564.0 (2025-08-11)

### New

- Initial support for GitHub Merge Queues
- Updates for Rust 1.89

## v0.563.0 (2025-08-06)

### New

- Implement GitHub SHA resolution for pull requests in coverage publish instead of relying on the sha being supplied via --override-commit-sha (#2293)

### Fixed

- Do not require a reference (branch, tag or pr) or commit time for the `coverage complete` subcommand (#2291)

## v0.562.0 (2025-08-05)

### Fixed

- Fix installation of libssl on Linux when installing Ruby (#2288)

## v0.561.0 (2025-08-04)

This release contains a breaking change for the `coverage publish` command.

Now the --validate flag will be enabled by default. This means the Qlty CLI will automatically validate your coverage reports before attempting to upload them. This allows you to identify and fix issues path matching issues much earlier in your dev process.

What This Means for You:

- Potential CI Build Failures: Once this change is implemented, if your current CI/CD pipeline uploads a report with mismatched paths, your builds will begin to fail when executing qlty coverage publish. To avoid disruption, you can begin validating your reports now (by using --validate ) to address any issues before this change takes effect.
- Quick Fix for Build Failures: If your builds start failing on Monday and you need to get them passing immediately, you can temporarily add the new --no-validate flag to your qlty coverage publish command. This will disable validation and allow your CI build to pass (though your coverage data will remain broken until you've uploaded a valid report).

We believe this change will significantly improve the accuracy and usability of your coverage data within Qlty. If you have any questions or require assistance, please don't hesitate to contact our support team.

See our [path fixing docs](https://docs.qlty.sh/coverage/path-fixing) for more information.

## v0.560.0 (2025-08-04)

### New

- Add no-op option '--no-validate' to support GitHub Action

## v0.559.0 (2025-08-04)

### New

- Add zizmor plugin (#2265)

### Fixed

- Remove branch requirement for coverage: instead, require branch, tag OR pull request (#2273)
- Filter broken pipe errors from Sentry reporting (#2255)
- Fix fmt prompt path targeting (#2230)

## v0.558.0 (2025-07-27)

### Improved

- Add installation error to stderr during tool installation error (#2231)
- Add output after installing githooks (#2217)

### Fixed

- Incorrect parameter counting for Kotlin functions with annotations (#2160)
- Honor ZDOTDIR environment variable in install.sh (#2240)

Thank you @voltechs for your contribution!

## v0.557.0 (2025-07-22)

### Fixed

- Respect Git `insteadOf` when fetching sources (#2235)

## v0.556.0 (2025-07-17)

### New

- Bubble installation log into build logs on error (#2215)
- Point to debug logs when lint errors occur (#2222)
- Add Coverprofile parser (#2225)

## v0.555.0 (2025-07-10)

No changes. (Release was triggered by CI workflow upgrades.)

## v0.552.0 (2025-07-09)

### New

- Batch file_coverages data in JSONL files (#2182)

## v0.548.0 (2025-06-27)

### Fixed

- Treat exceeding 50,000 total issues as a fatal error (#2178)

### Improved

- Lower issue JSONL file batch size (#2179)

## v0.547.0 (2025-06-27)

### Fixed

- Show issues for plugins with no end lines in diff mode (#2176)

### Improved

- Truncate issue snippets for maintainability issues (#2180)

## v0.546.0 (2025-06-24)

### New

- Add timestamps to coverage output (#2170)

## v0.545.0 (2025-06-24)

### New

- Make strip prefix coverage transformer optional (#2172)

## v0.544.0 (2025-06-24)

### New

- Support `coverage complete` command without Git (#2168)
- Allow `coverage publish` to run without Git when using `--override-commit-time` (#2167)

## v0.543.0 (2025-06-23)

### New

- Batch build messages and stats into smaller files (#2165)
- Batch build issues records into multiple JSONL files (#2157)
- Add `--override-commit-time` flag to `coverage publish` command (#2155)

## v0.542.0 (2025-06-19)

### New

- Batch build invocation records into multiple JSONL files (#2149)

## v0.541.0 (2025-06-11)

### New

- Add dotCover format support for coverage reports (#2143)

### Fixed

- Add eslint.config.ts as a known ESLint config file (#2137)

Thank you @kolarski for your contribution!

## v0.540.0 (2025-06-05)

### Fixed

- Truncate issue snippets to prevent large Issue records (#2135)

## v0.539.0 (2025-06-02)

### New

- Add support for `--sarif` flag to `qlty smells` command (#2037)

Thank you @ujlbu4 for your contribution!

### Fixed

- Reject coverage reports when branch name is missing (#2119)
- Handle terraform parser to handle missing location (#2129)
- Update shellcheck and tab column width (#2127)
- Only print identical warnings once (#2125)
- Pass proxy env variables to installations and invocations (#2126)
- Add ca-certificates to Docker image (#2124)
- Support head diff mode for `qlty smells` (#2039)

Thank you @relu and @ujlbu4 for your contributions!

## v0.538.0 (2025-05-31)

### New

- Add haml-lint plugin (#2112)
- Add ruff auto-formatting support (#2080)

### Improved

- Reject invalid configuration combinations in qlty.toml (#2077)
- Support Git fetches through HTTPS proxies (#2081)

### Fixed

- Include AWS response body in coverage upload error messages (#2085)
- Warn instead of error in `config migrate` if we can't find a plugin for a fetch item (#2096)
- Use system TLS certificate roots for downloads (#2075)
- Improve accuracy of field counting for Java (#2082)

## v0.537.0 (2025-05-30)

### New

- Add support for auto-detection of coverage variables for Travis CI users (#2108)

### Fixed

- Add more support for SimpleCov coverage formats (#2111)
- Fix shellcheck tab column handling in location ranges (#2099)

## v0.536.0 (2025-05-29)

### Improved

- Filter plugins in `qlty config migrate` based on .codeclimate.yml (#2094)
- Improve warning messages for deprecated configuration syntax (#2101)
- Report the number of files excluded for code coverage up to Qlty Cloud (#2098)

## v0.535.0 (2025-05-28)

### New

- Add support for `[[triage]]` blocks (replaces `[[override]]`) (#2005)
- Add support for `[[exclude]]` blocks (replaces `[[ignore]]`) (#1954)
- Support linux/arm64 platform in Docker image (#1990)

Thank you @ujlbu4 for your contribution of linux/arm64 Docker support!

### Improved

- Update many linter versions (#2029)
- Add output to indicate the number of excluded code coverage paths (#2078)
- Ignore note issues in Git pre-push hook (#2079)

### Fixed

- Eliminate panic from telemetry when network is disabled (#2086)

## v0.534.0 (2025-05-22)

### New

- Add terraform plugin with support for formatting and validation (#2067)

### Fixed

- Fix formatter invocation directory when runs from target_directory (#2066)

## v0.533.0 (2025-05-22)

### Improved

- Improve Git authentication to support credential configuration from gitconfig (#2068)

## v0.532.0 (2025-05-21)

### Improved

- Improve behavior of `qlty install` to better align with `qlty check` (#2064)

## v0.531.0 (2025-05-20)

### New

- Add extra trigger options: `agent`, `ide` (#2063)

### Improved

- Detect `biome.jsonc` as a config file for Biome plugin (#2059)
- Tighten tool install retry policy (#2060)
- Better error messages for errored downloads (#2055)
- Support HTTP proxies from env vars for tool downloads (#2056)

### Fixed

- Fix loading deep config files into staging (#2058)

Thank you @raybrownco for your contribution!

## v0.530.0 (2025-05-20)

This release failed and this version does not exist.

## v0.529.0 (2025-05-16)

### Fixed

- Fixed providing runtime env vars to tool execution (#2051)

## v0.528.0 (2025-05-16)

### New

- Add new `exported_config_paths` directive to allow sources to provide linter configs (#2044)

### Improved

- Only enable radarlint-ruby when a RadarLint config is present (#2047)

### Fixed

- Fix `suggested_mode` configuration for RadarLint (#2047)

## v0.527.0 (2025-05-15)

### New

- Add Ruby preflight dependency checks to Ruby binary install (#2028)

### Improved

- Treat hitting maximum total issues of 50k as a fatal error (#2027)
- Skip version check for Rust when using a named channel (#2046)
- Print coverage report URL at the end of `coverage complete` (#2036)
- Display version command on failure for user debuggability (#2031)

## v0.526.0 (2025-05-05)

### Improved

- Increase maximum total issues count from 10k to 50k (#2024)

## v0.525.0 (2025-05-05)

### New

- Add `--validate` option for `qlty coverage publish` (#1915)

### Improved

- Increase maximum issues per file limit from 100 to 500 (#2023)
- Automatically install sandboxes libyaml when installing Ruby on Linux (#2009)

### Fixed

- Disable binary installs of Ruby on Linux Musl platforms in favor of compilation (#2010)
- Allow coverage publish `--dry-run` to work without token (#2017)

## v0.524.0 (2025-05-03)

### New

- Add a `qlty coverage complete` sub-command (#2011)
- Add a new `--incomplete` argument to `qlty coverage publish` (#2006)
- Add optional `--name` argument to `qlty coverage publish` (#2015)

### Improved

- Auto-detect `.rubcoop-*.yml` files as RuboCop config files (#2016)
- Print coverage upload ID in `qlty coverage publish` output (#2014)

### Fixed

- Fix coverage format specification for absolute paths on Windows (#2013)
- Fix bubbling of stderr to tool install log files (#2008)

## v0.523.0 (2025-05-01)

### Improved

- Increase detail in error messages from `qlty coverage publish` (#2004)

## v0.522.0 (2025-05-01)

### New

- Add stringlint linter (<https://github.com/dral3x/StringsLint>) for Swift (#1987)
- Add SwiftFormat auto-formatter (<https://github.com/swiftlang/swift-format>) (#1986)
- Add support for a `source.toml` file in custom sources (#2000)

### Improved

- Improve subcommand descriptions in `--help` output (#1992)
- `qlty plugins enable` will now install linter configs like `qlty init` (#1997)

### Fixed

- Prevent installing linter configurations during init if another config is present (#1998)
- Fix TOML generated by `qlty init --source=...` (#1996)
- Fix TOML merging of arrays of tables when applying cascading configuration (#1995)
- Prevent `.qlty/.gitignore` from ignoring itself (#1988)
- Specify `suppported_platforms = ["macos"]` for SwiftLint (#1985)

## v0.521.0 (2025-04-29)

### Improved

- Print installation errors to CLI output (#1556)

### Fixed

- Fix golanglint-ci incorrectly downloading 32-bit binaries on Windows (#1989)

## v0.520.0 (2025-04-28)

### Improved

- Provide a default `.yamllint.yaml` when initializing yamllint (#1973)

### Fixed

- Fix a bug where yamllint would report errors on a hadolint config file (#1973)

## v0.519.0 (2025-04-28)

### New

- Add ast-grep plugin (#1972)
- Add Swift support for maintainability (complexity, duplication, smells, metrics) (#1971)

### Improved

- Add `**/templates/**` to default exclude patterns (#1967)
- Include Invocation ID in diagnostic messages for improved debugging (#1968)
- Simplify a few arguments for `qlty coverage publish` (#1965)
- Provide a default `.shellcheckrc` when initializing shellcheck (#1973)

### Fixed

- Fix parsing of Clover coverage data with repeated, non-adjacent XML elements (#1964)
- Fix compilation bug preventing default plugin configs from being installed during `qlty init` (#1983)
- Update hadolint to version 2.12.1-beta to fix on MacOS (#1981)

## v0.518.0 (2025-04-25)

### New

- Significantly improve output from `qlty coverage publish` to help setup and debugging (#1960)
- Print warnings when files in a coverage report are missing from disk (#1957)

### Fixed

- Fix Ruby download URLs to no longer depend on EOL Ubuntu 20.04 packages (#1966)

## v0.517.0 (2025-04-24)

### New

- Enhance CI with Buildkite Variable Support (#1933)

## v0.516.0 (2025-04-20)

### New

- Capture metadata about coverage uploader tools into coverage metadata (#1947)

### Improved

- Auto-detect `*.lcov` files as LCOV format (#1948)
- Automatically migrate Code Climate exclude_patterns (#1936)

## v0.515.0 (2025-04-20)

### Improved

- Adjust auto-generated fmt issues to `comment` mode (#1945)

### Fixed

- Fix missing code smells when ignore rules are used in qlty.toml (#1938)

## v0.514.0 (2025-04-20)

### Improved

- Exit early with good errors when there is a fatal error with coverage upload (#1950)

### Fixed

- Improve Clover XML parsing compatibility (#1944)

## v0.513.0 (2025-04-19)

### Fixed

- Fix detection of GitHub releases with `application/x-msdownload` MIME type on Windows (#1935)

## v0.512.0 (2025-04-19)

### New

- Add support for `--total-parts-count` to `qlty coverage publish` (#1913)

## v0.511.0 (2025-04-17)

### New

- Add support for installing using package lockfiles (#1658)

## v0.510.0 (2025-04-16)

### New

- Add dockerfmt plugin (#1865)

## v0.509.0 (2025-04-12)

### Improved

- Suggest known good versions of plugins (#1684)

## v0.508.0 (2025-04-09)

### Improved

- Update SARIF parser to support missing `uri` in `originalUriBaseIds` (#1884)

## v0.507.0 (2025-04-04)

### Fixed

- Fix bug where some plugins were inaccurately auto-initialized (#1881)

## v0.506.0 (2025-04-04)

### New

- Compile binaries for Linux Arm64 with Musl (#1626)

## v0.505.0 (2025-04-03)

### New

- Add SARIF output format for `qlty check` (#1595)

## v0.504.0 (2025-04-02)

### New

- `qlty init` will now suggest issue modes (#1628)

### Improved

- Fix panic crashes in certain edge case conditions and improve error messages (#1587)

## v0.503.0 (2025-03-28)

### Improved

- Improve plugin suggestions during `qlty init` (#1654)

## v0.502.0 (2025-03-27)

### Fixed

- Fix running `qlty check PATH` in a subdirectory (#1594)

## v0.501.0 (2025-03-27)

### New

- Update supported RadarLint version (#1579)

## v0.500.0 (2025-03-18)

### New

- Add php-cs-fixer plugin (#1580)

### Fixed

- Fix load path initialization bug affecting Ruby on Windows (#1585)
- Fix loading of RUBYLIB in a Gem-compatible way (#1583)

## v0.499.0 (2025-03-13)

### Improved

- Support `tool:ruleKey` matching in `[[override]]` blocks (#1564)
- Improve error handling for reading extra package data (#1566)
- Improve error handling when stylelint does not generate output (#1562)
- Output installation debug files in additional cases (#1554)
- Improve reliability of Composer package installs (#1555)

### Fixed

- Fix handling of `[[ignore]]` blocks with `rules = ["tool:rule"]` (#1563)

## v0.498.0 (2025-03-05)

### New

- Add checkstyle plugin (#1551)
- Add tool install debug files (#1543)

## v0.497.0 (2025-02-28)

### Improved

- Add stylelint 16 support (#1553)

## v0.496.0 (2025-02-27)

### Fixed

- Fix Git diff calculation in certain sub-path cases (#1550)
- Improve path resolution in auto-fixer (#1549)
- Fix y/n prompting bugs with lower/upper case combinations (#1548)

## v0.495.0 (2025-02-21)

### New

- Skip install errors when `--skip-errored-plugins` is enabled (#1534)

## v0.494.0 (2025-02-21)

### New

- Use Composer to install PHP plugins (#1517)

## v0.493.0 (2025-02-21)

### Fixed

- Fix fmt path issues with prefixes (#1533)

## v0.492.0 (2025-02-20)

### Fixed

- Fix plugin prefixes during `qlty init` (#1531)

## v0.491.0 (2025-02-20)

### BREAKING CHANGES

- Change warning about deprecated sources to an error (#1515)

## v0.490.0 (2025-02-18)

### New

- Add `--skip-missing-files` option to `coverage publish` (#1491)

### Improved

- Add phpcs.xml as a known config file for PHPCS (#1503)

## v0.489.0 (2025-02-18)

### Improved

- Reduce noisy logging into CLI log from dependencies (#1508)

## v0.488.0 (2025-02-18)

### Improved

- Log details when a fatal, unexpected error occurs while running a linter (#1513)
- Use Git metadata to improve issue cache accuracy (#1518)
- Treat missing phpstan output as an error (#1504)

### Fixed

- Fix bug in cache key calculation creating inaccurate results in some cases (#1509)

## v0.487.0 (2025-02-17)

### New

- Prompt users with Code Climate configs to run "config migrate" during init (#1409)

### Improved

- Auto-enable PHPStan only when a PHPStan config is found (#1512)

### Fixed

- Fix coverage parser when files have no hits (#1516)
- Only prompt the user to auto-format in correct mode (#1510)
- Fix format loop when run with `--fix` (#1514)
- Retain settings during find-and-fix loops (#1511)

## v0.486.0 (2025-02-17)

### New

- Add support for negated exclusion patterns (#1472)
- Support SimpleCov "merged" coverage format (#1493)

### Improved

- Update ruby-build definitions (#1502)

### Fixed

- Fix Ruby downloads on Linux arm64 (#1505)
- Fix Ruby installs in edge cases where version paths on disk do not match version string (#1497)
- Fix panic in package.json handling (#1492)
- Fix Ruby install for MacOS identification of arch with non-standard version numbering (#1500)

## v0.485.0 (2025-02-07)

### New

- Allow customizing plugin behavior when they do not generate any output (#1466)

## v0.484.0 (2025-02-07)

### New

- Detect SemaphoreCI environment variables for code coverage metadata (#1479)
- Add support for simplecov-json gem format (#1475)

### Improved

- Skip formatters when sampling issues during init (#1474)
- Always log stdout and stderr from prepare_script commands (#1480)

## v0.483.0 (2025-02-05)

### Fixed

- Fix bug where `[[ignore]]` without `file_patterns` would ignore everything (#1483)
- Fix applying formatting fixes from subdirectories (#1476)

## v0.482.0 (2025-02-05)

### Fixed

- Copy phpstan config files into sandbox (#1482)
- Fix Jacoco parser to not throw error when there are no lines for a source file (#1473)

## v0.481.0 (2025-02-04)

### Improved

- Improve error messaging when coverage upload token is invalid (#1462)
- Truncate very large strings when generating invocation data (#1464)

## v0.480.0 (2025-01-31)

### Fixed

- Fix panic when processing empty LCOV files with no coverage data (#1458)
- Fix panics editing code when a byte offset is not on a UTF-8 character boundry (#1460)

## v0.479.0 (2025-01-29)

### New

- Add support for Workspace-level code coverage upload tokens (#1445)

## v0.478.0 (2025-01-28)

### Improved

- Add CLI version to code coverage upload metadata (#1451)

## v0.477.0 (2025-01-28)

### Improved

- Upgrade Ruby runtime to v3.3.7 (#1449)

## v0.476.0 (2025-01-27)

### Improved

- Experimental: Add support for generating qlty.toml validation schema using Taplo (#1454)

### Fixed

- Throw an error if a prepare_script fails (#1448)
- Fix support for qlty-ignore directive on source files of unknown file types (#1447)

## v0.475.0 (2025-01-23)

### Improved

- Render column headers in verbose text output (#1437)

## v0.474.0 (2025-01-17)

### Improved

- Adjust kube-linter plugin to lint entire directory at once (#1438)

## v0.473.0 (2025-01-16)

### Improved

- Improve auto-generated .gitignore rules in .qlty/ folder (#1423)
- Support `%SRCROOT%` as a root path in SARIF parser (#1435)

## v0.472.0 (2025-01-14)

### Improved

- Default code coverage prefix stripping to workspace root (#1428)

## v0.471.0 (2025-01-14)

### Fixed

- Fix "Duplicate filename" bug when multiple coverage files had the same name (#1424)
- Fix panic when path for `qlty check <path>` is outside qlty directory (#1426)
- Fix off-by-1 offset in ripgrep plugin column info (#1427)

## v0.470.0 (2025-01-12)

### New

- Add `cache prune` subcommand to prune cached results, logs, and debug files (#1408)

## v0.469.0 (2025-01-11)

### New

- Add support for C# maintainability analysis (smells and metrics) (#1388)

## v0.468.0 (2025-01-09)

### New

- Upload raw coverage data with processed data to improve debugging experience (#1415)

### Improved

- Add `**/fixtures/**` to default exclusion patterns (#1384)

## v0.467.0 (2025-01-07)

### Improved

- Auto-initialize a new project when running "qlty plugins enable" (#1401)
- `qlty install` now installs all enabled plugins (#1397)
- Fix a concurrency deadlock during filesystem walking (#1412)
- Ignore Java `import` statements and C# `using` directives when calculating duplication (#1413)
- Improve error message when a plugin version is missing (#1394)

### Fixed

- Fix bug with code coverage paths processing (#1411)

## v0.466.0 (2025-01-02)

### New

- Add browser-based flow to authenticate the CLI as a Qlty Cloud user

## v0.465.0 (2024-12-19)

### New

- Prompt to format unformatted files when running `qlty check`
- Re-run analysis when fixes are applied to ensure fresh results

### Improved

- Add a warning when a deprecated repository-based default source is detected

### Fixed

- Fix cognitive complexity calculation for Ruby conditionals
- Don't print paths to non-existent install logs in error output
- When running as a Git pre-push hook, fallback to comparing against upstream if the remote head is not present locally
- Fix built-in duplication AST filters

## v0.464.0 (2024-12-19)

### New

- Interactively prompt to apply fixes by default (override with `--fix` or `--no-fix` arguments)
- Print fix suggestions diffs

## v0.463.0 (2024-12-10)

### New

- Print list of any unformatted files before issues
- Add ability to skip Git hooks executon by pressing enter key

## v0.462.0 (2024-12-09)

### New

- Add new `note` level for issues and use it with ripgrep
- Add `--summary` argument to `qlty check` to limit output to only counts

## v0.461.0 (2024-12-09)

### New

- Add `--no-fix` argument to `qlty check` to skip applying fixes
- Add plugin platform targetting via a new `supported_platforms` key

## v0.460.0 (2024-12-05)

### New

- Print a count of securty issues at the end of the output
- Experimental: Publish Docker images to GitHub Container Registry

### Improved

- In newly-generated `qlty.toml` files from `qlty init`, emit smell issues in `comment` mode instead of `block`
- Stop running plugins when we exceed the total maximum issue limit of 10k

## v0.459.0 (2024-12-05)

### Improved

- Disable plugins by adding `mode = "disabled"` instead of removing them from `qlty.toml`
- Reduce output when running without `--verbose`
- Moved invocation files to be stored in `out/`
- Automatically enable rustfmt if a rustfmt config file is found
- Minor improvements and cleanups to command output
- Shorted formatting of thread IDs printed to log files

### Fixed

- Improve data qualty of output Markdownlint issues
- Emit Hadolint style issues at `low` level (not `fmt`, which is reserved)
- Fix panic when running `qlty fmt` with a non-existent path argument

### Breaking

- Removed support for configuring sources as a hash in `qlty.toml` in favor of array notation

## v0.458.0 (2024-12-02)

### New

- Major change: Compile official plugin definitions into CLI binaries
- Add kube-linter plugin
- Automtically run `qlty fmt` if `qlty check --fix` applies autofixes

### Improved

- Detect and use Biome version from `package.json` if present
- Target more file types for Biome. Thank you @lamualfa for this contribution!
- Add operating system, CPU architecture, and build date to `qlty version` output
- Limit amount of results data processed to 100 MB
- Limit the maximum number of issues per file to 100
- Improve documentation for writing a new plugin

### Fixed

- Add targetting for `\*.mts`, `\*.cts`, `\*.mtsx`, and `\*.ctsx` extensions
- Prevent stack overflow panics when analyzing deeply nested ASTs

## v0.457.0 (2024-11-27)

### New

- Add `qlty githooks install` command to install Git pre-commit and pre-push hooks (alpha)
- Add `qlty githooks uninstall` command to remove Git hooks
- Add Reek plugin. Thank you @noahd1 for this contribution!

### Improved

- Support initializing running StandardRB run via Rubocop

### Fixed

- Don't apply unsafe fixes when running `qlty check --fix` unless `--unsafe` is specified
- When ESLint <= v5 crashes, avoid throwing errors about non-existant tempfiles
- Avoid panic when attempting to install shell completions for unknown shell
- Fix analysis of Go binary expressions and paramaters counts
- Fixed a bug with `qlty init` set up for ESLint
- Fixed a bug parsing Ruff output when it finds syntax errors

## v0.456.0 (2024-11-23)

### New

- Add `qlty plugins upgrade NAME` subcommand which upgrades to the highest, known good version of the plugin
- Add `qlty plugins disable NAME` subcommand

### Improved

- Add new Dependency Alert and Secret issue categories

### Fixed

- Don't modify `qlty.toml` when running `qlty plugins enable` with a plugin that is already enabled
- Do not automatically enable Hadolint because the latest release crashed on MacOS v15 Sequoia

## v0.455.0 (2024-11-17)

### New

- Publish the Qlty CLI as a public repository on GitHub (Fair Source License)
- Start of CHANGELOG
