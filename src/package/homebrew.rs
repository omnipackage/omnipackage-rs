//! macOS Homebrew formula, cross-compiled in a Linux container. No bottle: users need the Xcode Command Line Tools.
//!
//! Limits of cross-compiling for macOS from Linux (research 2026-12; verified on arm64 macOS 27 where noted):
//!
//! Rust: rust-lld + osxcross Open SDK (no Apple code) + clang/llvm-ar for C deps + llvm-lipo for universal2.
//! - Works: pure Rust; CoreFoundation, Security, SystemConfiguration, IOKit, FSEvents via the SDK's stubs;
//!   ring, aws-lc-sys, bundled sqlite, zstd. Verified: omnipackage itself (aws-lc-sys, rustls, SystemConfiguration).
//! - Caveats: vendored openssl (perl/make), cmake crates (toolchain file), bindgen (BINDGEN_EXTRA_CLANG_ARGS).
//! - No: system openssl or any Homebrew dylib; C/ObjC built against Foundation/AppKit headers (needs Apple's SDK);
//!   build.rs calling xcrun, swift, actool, ibtool or metal.
//! - Minimum macOS 11.0 (MACOSX_DEPLOYMENT_TARGET). lld signs only arm64 unless -adhoc_codesign is passed.
//! - GUI later: objc2/winit/wgpu link fine, .app + .zip can be made on Linux; Tauri's bundler and Swift need a Mac.
//!
//! Others: Go CGO_ENABLED=0, Bun, Deno, .NET 10 (not NativeAOT), libc-only C/C++/Zig/Nim/Odin via `zig cc` work.
//! Go with cgo and C/C++ using frameworks need an SDK. Java, Node SEA, Electron have caveats; Crystal is experimental.
//! No: Python/Ruby freezers, Swift, Haskell, OCaml, Flutter, Qt, GTK.

use crate::config::{Build, ImageCache, Repository, RepositoryProvider};
use crate::distros::Distro;
use crate::gpg::Key;
use crate::job_variables::JobVariables;
use crate::package::{Package, SetupStage};
use crate::template::{Template, Var};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::PathBuf;

const URL_PLACEHOLDER: &str = "@@OMNIPACKAGE_URL@@";
const SHA256_PLACEHOLDER: &str = "@@OMNIPACKAGE_SHA256@@";
const FORMULA_FILE: &str = "formula.rb";

#[derive(Debug, Clone)]
pub struct Homebrew {
    pub distro: Distro,
    pub source_dir: PathBuf,
    pub job_variables: JobVariables,
    pub distro_build_dir: PathBuf,
    pub image_cache: Option<ImageCache>,
    pub ignore_source_files: Vec<String>,

    mounts: HashMap<String, String>,
    commands: Vec<String>,
    build_output_dir: PathBuf,
    setup_stages: Vec<SetupStage>,
    gpgkey: Option<Key>,
}

impl Homebrew {
    pub fn new(distro: Distro, source_dir: PathBuf, job_variables: JobVariables, distro_build_dir: PathBuf, image_cache: Option<ImageCache>, ignore_source_files: Vec<String>) -> Self {
        Self {
            distro,
            source_dir,
            job_variables,
            image_cache,
            ignore_source_files,
            distro_build_dir: distro_build_dir.clone(),
            mounts: HashMap::new(),
            commands: Vec::new(),
            build_output_dir: distro_build_dir.clone(),
            setup_stages: Vec::new(),
            gpgkey: None,
        }
    }

    fn work_path(&self) -> PathBuf {
        self.distro_build_dir().join("work")
    }

    fn output_path(&self) -> PathBuf {
        self.distro_build_dir().join("output")
    }

    fn download_url(&self, config: &Repository) -> String {
        match config.provider {
            RepositoryProvider::S3 => self.distro_url(config),
            RepositoryProvider::LocalFs => format!("file://{}", self.distro_url(config)),
        }
    }
}

impl Package for Homebrew {
    fn setup_build(&mut self, config: Build) -> Result<(), anyhow::Error> {
        self.prepare_build_dir()?;
        let homebrew = config.homebrew.clone().ok_or_else(|| anyhow::anyhow!("homebrew config is missing"))?;

        let work_path = self.work_path();
        let output_path = self.output_path();
        std::fs::create_dir_all(&work_path).with_context(|| format!("cannot create directory {}", work_path.display()))?;
        std::fs::create_dir_all(&output_path).with_context(|| format!("cannot create directory {}", output_path.display()))?;

        let source_folder_name = format!("{}-{}", config.package_name, self.job_variables.version);

        let mut template_vars: HashMap<String, Var> = self.job_variables.to_template_vars();
        template_vars.extend(config.to_template_vars());
        template_vars.insert("formula_class".to_string(), formula_class(&config.package_name).into());
        template_vars.insert("url".to_string(), URL_PLACEHOLDER.into());
        template_vars.insert("sha256".to_string(), SHA256_PLACEHOLDER.into());
        let template = Template::from_file(self.source_dir.join(&homebrew.formula_template))?;
        template.render_to_file(template_vars, output_path.join(FORMULA_FILE))?;

        self.mounts.insert(self.source_dir.to_string_lossy().to_string(), "/source".to_string());
        self.mounts.insert(work_path.to_string_lossy().to_string(), "/work".to_string());
        self.mounts.insert(output_path.to_string_lossy().to_string(), "/output".to_string());

        if self.image_cache.is_none() {
            self.commands.extend(self.distro.setup(&config.build_dependencies));
            if let Some(bbs) = self.before_build_script("/source", &config) {
                self.commands.push(bbs);
            }
        }
        let src = format!("/work/{source_folder_name}");
        let build_script = if self.source_dir.join(&homebrew.build_script).exists() {
            format!("{src}/{}", homebrew.build_script)
        } else {
            homebrew.build_script
        };
        let rsync_excludes: String = self.ignore_source_files.iter().map(|p| format!(" --exclude='{p}'")).collect();
        self.commands.extend([
            format!("rsync -a{rsync_excludes} /source/ {src}/"),
            "mkdir -p /work/stage".to_string(),
            format!("export OMNIPACKAGE_VERSION='{}' OMNIPACKAGE_OUTPUT_DIR=/work/stage", self.job_variables.version),
            format!("cd {src}"),
            build_script,
            format!("tar -czf /output/{source_folder_name}-macos.tar.gz -C /work/stage ."),
        ]);

        self.build_output_dir = output_path;
        self.setup_stages.push(SetupStage::Build);

        Ok(())
    }

    fn setup_repository(&mut self, config: Repository) -> Result<(), anyhow::Error> {
        let gpgkey = self.prepare_gpgkey(&config)?;
        let (home_dir, repo_dir) = self.prepare_repository(&gpgkey)?;

        self.mounts.insert(home_dir.to_string_lossy().to_string(), "/omnipackage".to_string());
        self.mounts.insert(repo_dir.to_string_lossy().to_string(), "/repo".to_string());
        self.mounts.insert(self.output_path().to_string_lossy().to_string(), "/output".to_string());

        if self.image_cache.is_none() {
            self.commands.extend(self.distro.setup_repo.clone());
        }
        // tap.git comes prepopulated from the published repository, so the tap history stays linear for `brew update`
        self.commands.extend([
            "git config --global --add safe.directory '*'".to_string(),
            "cd /repo".to_string(),
            "cp /output/*.tar.gz /repo/".to_string(),
            "ARCHIVE=$(basename /output/*.tar.gz)".to_string(),
            r#"SHA256=$(sha256sum "$ARCHIVE" | cut -d' ' -f1)"#.to_string(),
            "([ -d tap.git ] || git init -q --bare -b main tap.git)".to_string(),
            "rm -rf /tmp/tap".to_string(),
            "git clone -q /repo/tap.git /tmp/tap".to_string(),
            "mkdir -p /tmp/tap/Formula".to_string(),
            format!(
                r#"sed -e "s|{URL_PLACEHOLDER}|{}/$ARCHIVE|g" -e "s|{SHA256_PLACEHOLDER}|$SHA256|g" /output/{FORMULA_FILE} > /tmp/tap/Formula/{}.rb"#,
                self.download_url(&config),
                config.package_name
            ),
            "cd /tmp/tap".to_string(),
            "git add -A".to_string(),
            format!(
                r#"(git diff --cached --quiet || git -c user.name=omnipackage -c user.email=omnipackage@localhost commit -q -m "{} {}")"#,
                config.package_name, self.job_variables.version
            ),
            "git push -q origin HEAD:refs/heads/main".to_string(),
            "git -C /repo/tap.git update-server-info".to_string(),
        ]);

        self.build_output_dir = self.output_path();
        self.setup_stages.push(SetupStage::Repository);
        self.gpgkey = Some(gpgkey);

        Ok(())
    }

    fn clone_box(&self) -> Box<dyn Package> {
        Box::new(self.clone())
    }

    fn source_dir(&self) -> PathBuf {
        self.source_dir.clone()
    }

    fn distro_build_dir(&self) -> PathBuf {
        self.distro_build_dir.clone()
    }

    fn distro(&self) -> Distro {
        self.distro.clone()
    }

    fn mounts(&self) -> HashMap<String, String> {
        self.mounts.clone()
    }

    fn commands(&self) -> Vec<String> {
        self.commands.clone()
    }

    fn build_output_dir(&self) -> PathBuf {
        self.build_output_dir.clone()
    }

    fn setup_stages(&self) -> Vec<SetupStage> {
        self.setup_stages.clone()
    }

    fn gpgkey(&self) -> Option<Key> {
        self.gpgkey.clone()
    }

    fn image_cache(&self) -> Option<ImageCache> {
        self.image_cache.clone()
    }
}

// port of Homebrew's Formulary.class_s
fn formula_class(name: &str) -> String {
    let mut chars = name.chars();
    let capitalized: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect(),
        None => String::new(),
    };
    let camel = regex::Regex::new(r"[-_.\s]([a-zA-Z0-9])").unwrap().replace_all(&capitalized, |c: &regex::Captures| c[1].to_uppercase());
    let plus = camel.replace('+', "x");
    regex::Regex::new(r"(.)@(\d)").unwrap().replace(&plus, "${1}AT${2}").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{HomebrewConfig, LocalFsConfig, S3Config};
    use crate::distros::Distros;
    use crate::gpg::Gpg;

    fn gpg_available() -> bool {
        std::process::Command::new("gpg")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn make_homebrew(dir: &tempfile::TempDir, ignore_source_files: Vec<String>) -> Homebrew {
        let source_dir = dir.path().join("source");
        let build_dir = dir.path().join("build");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::create_dir_all(&build_dir).unwrap();
        Homebrew::new(Distros::get().by_id("macos"), source_dir, JobVariables::new("1.2.3".to_string()), build_dir, None, ignore_source_files)
    }

    fn make_build_config(dir: &tempfile::TempDir, build_script: &str) -> Build {
        std::fs::write(
            dir.path().join("source/formula.rb.liquid"),
            "class {{ formula_class }} < Formula\n  desc \"{{ description }}\"\n  url \"{{ url }}\"\n  sha256 \"{{ sha256 }}\"\n  version \"{{ version }}\"\nend\n",
        )
        .unwrap();
        Build {
            distro: "macos".to_string(),
            package_name: "my-app".to_string(),
            maintainer: "Test <test@test.com>".to_string(),
            homepage: "https://example.com".to_string(),
            description: "Test package".to_string(),
            build_dependencies: vec!["clang".to_string()],
            runtime_dependencies: vec![],
            before_build_script: Some(".omnipackage/install_toolchain.sh".to_string()),
            rpm: None,
            deb: None,
            pacman: None,
            homebrew: Some(HomebrewConfig {
                formula_template: "formula.rb.liquid".to_string(),
                build_script: build_script.to_string(),
            }),
            rest: HashMap::new(),
        }
    }

    fn make_repository_config(gpg_private_key: &str, provider: RepositoryProvider) -> Repository {
        use base64::{Engine, engine::general_purpose};
        Repository {
            name: "test-repo".to_string(),
            provider: provider.clone(),
            localfs: (provider == RepositoryProvider::LocalFs).then(|| LocalFsConfig { path: "/srv/repo".to_string() }),
            s3: (provider == RepositoryProvider::S3).then(|| S3Config {
                bucket: "test-bucket".to_string(),
                path_in_bucket: Some("packages".to_string()),
                bucket_public_url: Some("https://cdn.example.com".to_string()),
                endpoint: "https://s3.example.com".to_string(),
                access_key_id: "keyid".to_string(),
                secret_access_key: "secret".to_string(),
                region: Some("us-east-1".to_string()),
                force_path_style: false,
                cloudflare_zone_id: None,
                cloudflare_api_token: None,
            }),
            gpg_private_key_base64: general_purpose::STANDARD.encode(gpg_private_key),
            package_name: "my-app".to_string(),
            retain_packages: 0,
            rest: HashMap::new(),
        }
    }

    #[test]
    fn setup_build_renders_formula_with_placeholders() {
        let dir = tempfile::tempdir().unwrap();
        let mut homebrew = make_homebrew(&dir, vec![]);

        homebrew.setup_build(make_build_config(&dir, "make dist")).unwrap();

        let formula = std::fs::read_to_string(homebrew.build_output_dir().join(FORMULA_FILE)).unwrap();
        assert_eq!(
            formula,
            "class MyApp < Formula\n  desc \"Test package\"\n  url \"@@OMNIPACKAGE_URL@@\"\n  sha256 \"@@OMNIPACKAGE_SHA256@@\"\n  version \"1.2.3\"\nend\n"
        );
        assert!(homebrew.build_output_dir().ends_with("output"));
        assert!(homebrew.setup_stages().contains(&SetupStage::Build));
    }

    #[test]
    fn setup_build_runs_build_script_in_staged_source_and_archives_output() {
        let dir = tempfile::tempdir().unwrap();
        let mut homebrew = make_homebrew(&dir, vec![".git".to_string(), "/target".to_string()]);
        let config = make_build_config(&dir, "make dist");
        let distro_setup = homebrew.distro().setup(&config.build_dependencies);

        homebrew.setup_build(config).unwrap();

        let commands = homebrew.commands();
        for expected in &distro_setup {
            assert!(commands.contains(expected), "missing distro setup command: {expected}");
        }
        let tail = &commands[distro_setup.len() + 1..];
        assert_eq!(
            tail,
            [
                "rsync -a --exclude='.git' --exclude='/target' /source/ /work/my-app-1.2.3/",
                "mkdir -p /work/stage",
                "export OMNIPACKAGE_VERSION='1.2.3' OMNIPACKAGE_OUTPUT_DIR=/work/stage",
                "cd /work/my-app-1.2.3",
                "make dist",
                "tar -czf /output/my-app-1.2.3-macos.tar.gz -C /work/stage .",
            ]
        );
        assert!(commands.contains(&".omnipackage/install_toolchain.sh".to_string()));
        let mounts = homebrew.mounts();
        for target in ["/source", "/work", "/output"] {
            assert!(mounts.values().any(|v| v == target), "missing mount {target}");
        }
    }

    #[test]
    fn setup_build_runs_build_script_file_from_staged_source() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("source/.omnipackage/homebrew")).unwrap();
        std::fs::write(dir.path().join("source/.omnipackage/homebrew/build.sh"), "").unwrap();
        let mut homebrew = make_homebrew(&dir, vec![]);

        homebrew.setup_build(make_build_config(&dir, ".omnipackage/homebrew/build.sh")).unwrap();

        assert!(homebrew.commands().contains(&"/work/my-app-1.2.3/.omnipackage/homebrew/build.sh".to_string()));
    }

    #[test]
    fn setup_build_fails_without_homebrew_config() {
        let dir = tempfile::tempdir().unwrap();
        let mut homebrew = make_homebrew(&dir, vec![]);
        let mut config = make_build_config(&dir, "make dist");
        config.homebrew = None;

        assert!(homebrew.setup_build(config).is_err());
    }

    #[test]
    fn setup_repository_commits_formula_with_url_and_sha_to_tap() {
        if !gpg_available() {
            return;
        }
        let gpg_key = Gpg::new().generate_keys("Test", "test@example.com").unwrap();
        for (provider, url) in [
            (RepositoryProvider::S3, "https://cdn.example.com/packages/macos"),
            (RepositoryProvider::LocalFs, "file:///srv/repo/macos"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut homebrew = make_homebrew(&dir, vec![]);

            homebrew.setup_repository(make_repository_config(&gpg_key.priv_key, provider)).unwrap();

            let commands = homebrew.commands();
            let sed = commands.iter().find(|c| c.starts_with("sed ")).unwrap();
            assert!(sed.contains(&format!("s|@@OMNIPACKAGE_URL@@|{url}/$ARCHIVE|g")), "{sed}");
            assert!(sed.ends_with("/output/formula.rb > /tmp/tap/Formula/my-app.rb"), "{sed}");
            assert!(commands.iter().any(|c| c.contains("commit -q -m \"my-app 1.2.3\"")));
            assert!(commands.contains(&"git -C /repo/tap.git update-server-info".to_string()));
            assert!(homebrew.mounts().values().any(|v| v == "/repo"));
            assert!(homebrew.setup_stages().contains(&SetupStage::Repository));
            assert!(homebrew.gpgkey().is_some());
        }
    }

    #[test]
    fn class_names_match_homebrew() {
        assert_eq!(formula_class("ophello"), "Ophello");
        assert_eq!(formula_class("my-app"), "MyApp");
        assert_eq!(formula_class("foo_bar.baz"), "FooBarBaz");
        assert_eq!(formula_class("foo@1"), "FooAT1");
        assert_eq!(formula_class("libc++"), "Libcxx");
        assert_eq!(formula_class("MPZ"), "Mpz");
    }
}
