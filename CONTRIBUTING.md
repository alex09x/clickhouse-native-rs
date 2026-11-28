# Contributing

Bug reports and pull requests are welcome.

## Changes

1. Open an issue that describes the problem or the feature, or pick an
   existing one.
2. Work on a branch named `feat/<short-name>` or `fix/<short-name>` from `main`.
3. Add tests for the change. Integration tests talk to a real server and live
   in `tests/`.
4. In the same pull request:
   - raise the minor version in `Cargo.toml` (2.0.0 becomes 2.1.0); a fix for
     a bug in the latest release may raise the patch version instead;
   - add an entry at the top of `CHANGELOG.md`;
   - update the install snippet in `README.md` and `src/lib.rs` when the
     major version changes.
5. Open the pull request against `main` with what changed, why, and how it was
   checked, and link the issue (`Closes #N`).

A change that breaks the public API needs a new major version and is
discussed in its issue first. A new column type is not such a change:
`Value`, `ValueRef` and `SqlType` are `#[non_exhaustive]`, so new variants
come in minor versions.

## Building and testing

The project builds with [Mitts](https://mittsbuild.com).

```sh
mitts fmt --all --check
mitts clippy --all-targets -- -D warnings
mitts clippy --all-targets --features tls-rustls -- -D warnings
mitts clippy --all-targets --features tls-native-tls -- -D warnings
mitts clippy --all-targets --no-default-features --features async_std -- -D warnings
```

The tests need a ClickHouse server:

```sh
docker compose up -d
DATABASE_URL="tcp://localhost:9000?compression=lz4" mitts test
```

CI runs the same checks against ClickHouse 26.3, 26.8 and 26.11, and the TLS
tests with rustls and native-tls.

## Benchmark

```sh
DATABASE_URL="tcp://localhost:9000?compression=lz4" mitts bench --bench trades
```

`ROWS` and `ITERATIONS` change the block size and the number of runs.

See [RELEASING.md](RELEASING.md) for how a merged change is released.
