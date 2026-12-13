# omnipackage e2e test

End-to-end happy-path test for `omnipackage init` + build + install.
For each project type, generates a hello-world package, installs it in a
fresh distro container, runs the binary, and asserts the output line.

This is a **manual developer tool** — not run by `cargo test`.

## Run

```sh
bash tests/e2e/run.sh
```

Defaults: 8 project types × 8 distros (one recent per family) = 64 builds.
Plan on ~2 hours for a full clean run.

## Knobs

| Env var      | Default                              | Notes                                          |
|--------------|--------------------------------------|------------------------------------------------|
| `TYPES`      | `c cpp cmake rust go python ruby crystal` | Restrict to a subset for faster runs       |
| `DISTROS`    | `opensuse_16.0 fedora_42 debian_13 ubuntu_24.04 almalinux_10 rockylinux_9 mageia_9 arch` | Restrict distros |
| `RUNTIME`    | `podman`                             | Set to `docker` if you don't have podman       |
| `VERBOSE`    | `0`                                  | `1` streams build output instead of capturing  |
| `TMP_ROOT`   | `/tmp/omnipackage-e2e`               | Where workdir/build_dir/repo/logs go — point elsewhere if `/tmp` is small (a full run can use 5–20 GB). All artifacts stay there for inspection; clean up with `rm -rf $TMP_ROOT`. |
| `OMNIPACKAGE_BIN` | `target/debug/omnipackage`      | Override binary path                           |

```sh
# Quick smoke
TYPES=rust DISTROS=fedora_42 bash tests/e2e/run.sh

# Wider coverage on rpm only
DISTROS="fedora_42 almalinux_10 rockylinux_9 opensuse_tumbleweed" \
    bash tests/e2e/run.sh

# Debug a specific failure
TYPES=python DISTROS=debian_13 VERBOSE=1 bash tests/e2e/run.sh
```

## What it does per (type, distro)

1. Copy `tests/e2e/projects/<type>/` → tmpdir.
2. `omnipackage init <tmpdir>` → scaffolds `.omnipackage/`. **No `--type`** —
   detection is part of what we're testing. The fixture's marker files
   (`Cargo.toml`, `go.mod`, `CMakeLists.txt`, etc.) must lead to the right
   project type; mismatch is reported as `detect-<wrong-type>` failure.
3. Redirect the generated `config.yml` localfs path from `${HOME}/<pkg>-repo`
   to `$TMP_ROOT/omni-e2e-<type>-repo`.
4. `omnipackage gpg generate ... --format base64` → write `GPG_KEY=...` to
   `<tmpdir>/.env` so the publish stage has a key to sign with.
5. `omnipackage release <tmpdir> --repository "Local test" --distros <distros>`
   — exercises build + publish + signing end-to-end.
6. Locate artifact in `<repo_dir>/<distro>/**/*.{rpm,deb,pkg.tar.zst}`.
7. Spin up fresh distro container, mount artifact, install via the distro's
   native package manager (so runtime deps get pulled), run
   `helloworld-<type>`, grep for `hello from <type> 1.2.3`.

## Distros chosen (one per family)

| Family     | Distro id              | Image                |
|------------|------------------------|----------------------|
| openSUSE   | `opensuse_tumbleweed`  | `opensuse/tumbleweed`|
| Fedora     | `fedora_42`            | `fedora:42`          |
| Debian     | `debian_13`            | `debian:trixie`      |
| Ubuntu     | `ubuntu_24.04`         | `ubuntu:24.04`       |
| AlmaLinux  | `almalinux_10`         | `almalinux:10`       |
| Rocky      | `rockylinux_9`         | `rockylinux/rockylinux:9` |
| Mageia     | `mageia_9`             | `mageia:9`           |
| Arch Linux | `arch`                 | `archlinux:latest`   |

## What it does NOT cover

- electron, tauri (GUI apps; headless verification is a separate problem).
- generic (no detection target by definition).
- Multi-version distros within a family.
- Publish flow (S3, repository signing) — `release` not exercised.
- Upgrade scenarios.

## Troubleshooting

Everything from a run lives under `$TMP_ROOT/<type>/`:

```
<type>/
  source/    fixture + .omnipackage/ (rendered config) + .env
  build/     per-distro container output (rpmbuild / debuild trees)
  repo/      localfs repo with the published .rpm/.deb/.pkg.tar.zst under <distro>/
  logs/      init.log, gpg.log, release.log, <distro>.verify.log
```

Re-running a type wipes `$TMP_ROOT/<type>/` fresh. Clean up everything
with `rm -rf $TMP_ROOT` when you're done.

Common failure modes:
- **build fails for distro X**: usually a missing build dep — inspect
  `<log>.build.log` and patch the embedded template at
  `src/init/templates/<type>/config.yml`.
- **install fails in container**: runtime dep missing. Check the
  `verify.log` for `Unable to locate package` (apt) / `nothing provides`
  (dnf). Add to `runtime_dependencies:` in the template.
- **binary not found**: the spec/rules `%files` or `install` paths don't
  match the slug. Rare, but indicates a template bug.

## macOS (Homebrew) target

`tests/e2e/macos.sh` is a separate manual test for the `macos` target. It builds and publishes on a Linux host with podman or docker, then drives a Mac over ssh. The Mac needs only Homebrew and the Xcode Command Line Tools:

```sh
cargo build && MAC_HOST=user@mac sh tests/e2e/macos.sh
```

It uses the fixture `tests/fixtures/macos_project`: a Rust hello world that links CoreFoundation through `iana-time-zone`. The script copies in the Rust init template's `homebrew/install_toolchain.sh` and `homebrew/build.sh`, so the real templates are tested: a universal binary cross-compiled with the osxcross Open SDK. Then:
1. `release` 1.0.0 to the `R2 test` repository, `build` 1.0.1 into a separate build dir.
2. On the Mac: `brew tap` and `brew install` 1.0.0. Asserts no bottle was poured, no quarantine flag, a valid ad-hoc signature, both arm64 and x86_64 slices, and the output.
3. `publish` 1.0.1, checks retention removed the 1.0.0 archive, then on the Mac `brew update && brew upgrade` and `brew test`.
4. Reinstalls on the Mac through the generated `install.sh`.

| Env var      | Default            | Notes |
|--------------|--------------------|-------|
| `MAC_HOST`   | required           | ssh destination of the Mac |
| `ENV_FILE`   | `<repo>/.env`      | Must provide the `CLOUDFLARE_*` vars for `R2 test`; a throwaway GPG key is added |
| `OMNIPACKAGE_BIN` | `target/debug/omnipackage` | |

Remove the published files afterwards with `ruby scripts/clear_bucket.rb repositories-test macos-e2e`.
