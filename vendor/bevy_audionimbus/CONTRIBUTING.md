# Contributing

## Building and testing

You need clang (bindgen), and on Linux the ALSA and udev headers and
[mold](https://github.com/rui314/mold): `.cargo/config.toml` links with it, several times faster
than the default linker (`pacman -S mold`, `apt-get install mold`).

The tests run against the real Steam Audio library, which the `auto-install` feature downloads
once (≈180 MB, cached in `target/`). They run with [cargo-nextest](https://nexte.st):

```sh
cargo nextest run --features auto-install,kira,firewheel   # unit and integration tests
cargo test --features auto-install,kira,firewheel --doc    # doc tests, the README's examples among them
cargo clippy --all-targets --features auto-install,kira,firewheel -- -D warnings
cargo fmt --all
```

CI (`.forgejo/workflows/ci.yml`) runs exactly that, plus clippy without any backend feature and
`cargo package`; the commit title check below is `.forgejo/workflows/commits.yml`. The crate needs
Rust 1.97.1 or newer (Bevy 0.20's minimum).

## Commit messages

Every commit and every pull request title follows
[Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/):

```text
<type>(<optional scope>): <summary>

<optional body: what and why>

<optional footer, e.g. BREAKING CHANGE: …>
```

- **Types:** `feat`, `fix`, `refactor`, `perf`, `docs`, `test`, `build`, `ci`, `chore`, `revert`.
- **Scope** is optional and names the module: `fix(processor): …`, `feat(kira): …`,
  `chore(deps): …`.
- **Summary** in the imperative, lower case after the colon, no full stop, at most 72 characters
  for the whole line: `fix(geometry): rebuild a mesh whose asset was reloaded`.
- A change that breaks the public API gets a `!` after the type or scope (`feat(source)!: …`)
  and a `BREAKING CHANGE:` footer saying what users have to change.

Pull requests are squashed on merge, so the title is the commit that lands on `main`. CI checks
it (`.forgejo/scripts/conventional-commits.sh`, which you can also run locally with a title as
argument) and checks every commit pushed to `main` directly — without the ` (#N)` a squash merge
appends, so a title may use all 72 characters.

## Releases

Releases are automatic ([release-plz](https://release-plz.dev), `release-plz.toml`):

- After every push to `main`, the pull request **"chore: release vX.Y.Z"** is opened or updated.
  It bumps the version from the commits since the last tag — `fix` a patch release, `feat` a
  minor one from 1.0 on, `!` a breaking one, with cargo-semver-checks catching API breaks a
  commit did not announce — and writes `CHANGELOG.md`. Only `feat`, `fix`, `perf`, `refactor`
  and `revert` commits open one; `build`, `ci`, `docs`, `test` and `chore` wait for the next
  release.
- Merging it raises the version on `main`; the next release run sees a version crates.io does not
  have yet and releases it: it tags the commit `vX.Y.Z`, publishes the crate to crates.io, creates
  the Forgejo release with the changelog section as notes, publishes the same version to the
  organisation's cargo registry on Forgejo Packages (registry `forgejo` in `.cargo/config.toml`)
  and attaches the `.crate` file to the release. That last part is
  `.forgejo/scripts/forgejo-packages.sh`; it only adds what is missing, so re-running the release
  workflow (`workflow_dispatch`) repairs a run that failed half-way.

Never bump the version or edit the released sections of `CHANGELOG.md` by hand; edit the release
pull request instead if its wording needs a touch.

Dependencies, action versions and tool versions are kept current by Renovate
(`renovate.json5`), weekly. bevy, kira, audionimbus and Firewheel (`firewheel`, `firewheel-core`)
minor updates are excluded: they change this crate's API and are done by hand; `firewheel-core`
moves together with bevy_seedling. rodio stays on the version `bevy_audio` uses.
