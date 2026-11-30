# Clippy

[Clippy](https://github.com/rust-lang/rust-clippy) is the official Rust linter — a collection of lints to catch common mistakes and improve Rust code quality.

## Enabling Clippy

Enabling with the `qlty` CLI:

```bash
qlty plugins enable clippy
```

Or by editing `qlty.toml`:

```toml
# Always use the latest version
[[plugin]]
name = "clippy"

# OR pin to a specific version
[[plugin]]
name = "clippy"
version = "X.Y.Z"
```

## Auto-enabling

Clippy will be automatically enabled by `qlty init` when Rust files are present.

Clippy will be automatically enabled by `qlty init` when Rust files are present.

## Languages and file types

Clippy analyzes: Rust (`.rs`). It requires a `Cargo.toml` in the scanned directory or a parent directory.

## Configuration files

- [`clippy.toml` / `.clippy.toml`](https://doc.rust-lang.org/clippy/configuration.html)

To keep your project tidy, you can move configuration files into `.qlty/configs` and Qlty will find and use them when running Clippy.

## Troubleshooting

**"failed to parse lock file" or "failed to parse manifest" error.**
Qlty runs Clippy with its own Rust toolchain, which may be older than the one your project uses. Regenerating `Cargo.lock` with your toolchain won't help, because it writes the same lock file version again. Instead, pin the Rust version your project uses in `qlty.toml`, replacing `X.Y.Z`:

```toml
[runtimes.enabled]
rust = "X.Y.Z"
```

**"cannot create the lock file" or "cannot update the lock file" error.**
Qlty runs Clippy with `--locked`, so Cargo won't write `Cargo.lock`. Run `cargo generate-lockfile` or `cargo build`, and commit `Cargo.lock`.

## Links

- [Clippy on GitHub](https://github.com/rust-lang/rust-clippy)
- [Clippy plugin definition](https://github.com/qltysh/qlty-plugins/tree/main/plugins/linters/clippy)
- [Clippy releases](https://github.com/rust-lang/rust-clippy/releases)
- [Qlty's open source plugin definitions](https://github.com/qltysh/qlty-plugins/tree/main/plugins/linters)

## License

Clippy is licensed under the [MIT License](https://github.com/rust-lang/rust-clippy/blob/master/LICENSE-MIT) and the [Apache License 2.0](https://github.com/rust-lang/rust-clippy/blob/master/LICENSE-APACHE).
