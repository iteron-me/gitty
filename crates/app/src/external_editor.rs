use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use jetdiff_git_core::strip_windows_verbatim_prefix;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternalEditorId {
    Auto,
    Cursor,
    VsCode,
    Antigravity,
    Windsurf,
    AndroidStudio,
    IntelliJIdea,
    WebStorm,
    PyCharm,
    GoLand,
    CLion,
    RustRover,
    PhpStorm,
    RubyMine,
    Rider,
    Zed,
    SublimeText,
    Xcode,
    SystemDefault,
}

impl ExternalEditorId {
    pub const DETECTABLE: [Self; 17] = [
        Self::Cursor,
        Self::VsCode,
        Self::Antigravity,
        Self::Windsurf,
        Self::AndroidStudio,
        Self::IntelliJIdea,
        Self::RustRover,
        Self::WebStorm,
        Self::PyCharm,
        Self::GoLand,
        Self::CLion,
        Self::PhpStorm,
        Self::RubyMine,
        Self::Rider,
        Self::Zed,
        Self::SublimeText,
        Self::Xcode,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Cursor => "Cursor",
            Self::VsCode => "VS Code",
            Self::Antigravity => "Antigravity",
            Self::Windsurf => "Windsurf",
            Self::AndroidStudio => "Android Studio",
            Self::IntelliJIdea => "IntelliJ IDEA",
            Self::WebStorm => "WebStorm",
            Self::PyCharm => "PyCharm",
            Self::GoLand => "GoLand",
            Self::CLion => "CLion",
            Self::RustRover => "RustRover",
            Self::PhpStorm => "PhpStorm",
            Self::RubyMine => "RubyMine",
            Self::Rider => "Rider",
            Self::Zed => "Zed",
            Self::SublimeText => "Sublime Text",
            Self::Xcode => "Xcode",
            Self::SystemDefault => "System Default",
        }
    }

    pub fn config_key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cursor => "cursor",
            Self::VsCode => "vscode",
            Self::Antigravity => "antigravity",
            Self::Windsurf => "windsurf",
            Self::AndroidStudio => "android-studio",
            Self::IntelliJIdea => "intellij-idea",
            Self::WebStorm => "webstorm",
            Self::PyCharm => "pycharm",
            Self::GoLand => "goland",
            Self::CLion => "clion",
            Self::RustRover => "rustrover",
            Self::PhpStorm => "phpstorm",
            Self::RubyMine => "rubymine",
            Self::Rider => "rider",
            Self::Zed => "zed",
            Self::SublimeText => "sublime",
            Self::Xcode => "xcode",
            Self::SystemDefault => "system",
        }
    }

    pub fn from_config_key(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cursor" => Self::Cursor,
            "vscode" | "code" => Self::VsCode,
            "antigravity" | "agy" => Self::Antigravity,
            "windsurf" => Self::Windsurf,
            "android-studio" | "studio" => Self::AndroidStudio,
            "intellij-idea" | "idea" => Self::IntelliJIdea,
            "webstorm" => Self::WebStorm,
            "pycharm" => Self::PyCharm,
            "goland" => Self::GoLand,
            "clion" => Self::CLion,
            "rustrover" => Self::RustRover,
            "phpstorm" => Self::PhpStorm,
            "rubymine" => Self::RubyMine,
            "rider" => Self::Rider,
            "zed" => Self::Zed,
            "sublime" | "subl" => Self::SublimeText,
            "xcode" => Self::Xcode,
            "system" => Self::SystemDefault,
            _ => Self::Auto,
        }
    }

    fn is_vscode_family(self) -> bool {
        matches!(
            self,
            Self::Cursor | Self::VsCode | Self::Antigravity | Self::Windsurf
        )
    }

    fn is_jetbrains_family(self) -> bool {
        matches!(
            self,
            Self::AndroidStudio
                | Self::IntelliJIdea
                | Self::WebStorm
                | Self::PyCharm
                | Self::GoLand
                | Self::CLion
                | Self::RustRover
                | Self::PhpStorm
                | Self::RubyMine
                | Self::Rider
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedEditor {
    pub id: ExternalEditorId,
    pub executable: PathBuf,
}

#[cfg(target_os = "windows")]
fn configure_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn configure_no_window(_cmd: &mut Command) {}

fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            dirs.push(home.join(".local/bin"));
            dirs.push(home.join("Library/Application Support/JetBrains/Toolbox/scripts"));
        }
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.push(PathBuf::from("/usr/bin"));
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            dirs.push(local.join("JetBrains\\Toolbox\\scripts"));
            dirs.push(local.join("Programs\\cursor\\resources\\app\\bin"));
            dirs.push(local.join("Programs\\Microsoft VS Code\\bin"));
            dirs.push(local.join("Programs\\Windsurf\\bin"));
        }
    }

    for name in names {
        for dir in &dirs {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            #[cfg(target_os = "windows")]
            {
                for ext in [".cmd", ".exe", ".bat"] {
                    let with_ext = dir.join(format!("{name}{ext}"));
                    if with_ext.is_file() {
                        return Some(with_ext);
                    }
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn find_macos_bundle_bin(app_names: &[&str], rel_bin_paths: &[&str]) -> Option<PathBuf> {
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        roots.push(home.join("Applications"));
        roots.push(home.join("Applications/JetBrains Toolbox"));
    }
    for root in roots {
        for app in app_names {
            let bundle = root.join(app);
            if !bundle.exists() {
                continue;
            }
            for rel in rel_bin_paths {
                let bin = bundle.join(rel);
                if bin.is_file() {
                    return Some(bin);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn find_windows_install_bin(rel_candidates: &[(&str, &str)]) -> Option<PathBuf> {
    for (env_key, rel) in rel_candidates {
        if let Some(base) = std::env::var_os(env_key).map(PathBuf::from) {
            let full = base.join(rel);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

fn detect_single_editor(id: ExternalEditorId) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        match id {
            ExternalEditorId::Cursor => find_macos_bundle_bin(
                &["Cursor.app"],
                &["Contents/Resources/app/bin/cursor"],
            )
            .or_else(|| find_on_path(&["cursor"])),
            ExternalEditorId::VsCode => find_macos_bundle_bin(
                &["Visual Studio Code.app", "Visual Studio Code - Insiders.app"],
                &["Contents/Resources/app/bin/code"],
            )
            .or_else(|| find_on_path(&["code"])),
            ExternalEditorId::Antigravity => find_on_path(&["agy", "antigravity"]).or_else(|| {
                find_macos_bundle_bin(
                    &["Antigravity.app"],
                    &[
                        "Contents/Resources/app/bin/agy",
                        "Contents/Resources/app/bin/antigravity",
                    ],
                )
            }),
            ExternalEditorId::Windsurf => find_macos_bundle_bin(
                &["Windsurf.app"],
                &["Contents/Resources/app/bin/windsurf"],
            )
            .or_else(|| find_on_path(&["windsurf"])),
            ExternalEditorId::AndroidStudio => find_on_path(&["studio"]).or_else(|| {
                find_macos_bundle_bin(
                    &["Android Studio.app", "Android Studio Preview.app"],
                    &["Contents/MacOS/studio"],
                )
            }),
            ExternalEditorId::IntelliJIdea => find_on_path(&["idea"]).or_else(|| {
                find_macos_bundle_bin(
                    &[
                        "IntelliJ IDEA.app",
                        "IntelliJ IDEA CE.app",
                        "IntelliJ IDEA Ultimate.app",
                    ],
                    &["Contents/MacOS/idea"],
                )
            }),
            ExternalEditorId::WebStorm => find_on_path(&["webstorm"]).or_else(|| {
                find_macos_bundle_bin(&["WebStorm.app"], &["Contents/MacOS/webstorm"])
            }),
            ExternalEditorId::PyCharm => find_on_path(&["pycharm"]).or_else(|| {
                find_macos_bundle_bin(
                    &["PyCharm.app", "PyCharm CE.app"],
                    &["Contents/MacOS/pycharm"],
                )
            }),
            ExternalEditorId::GoLand => find_on_path(&["goland"]).or_else(|| {
                find_macos_bundle_bin(&["GoLand.app"], &["Contents/MacOS/goland"])
            }),
            ExternalEditorId::CLion => find_on_path(&["clion"]).or_else(|| {
                find_macos_bundle_bin(&["CLion.app"], &["Contents/MacOS/clion"])
            }),
            ExternalEditorId::RustRover => find_on_path(&["rustrover"]).or_else(|| {
                find_macos_bundle_bin(&["RustRover.app"], &["Contents/MacOS/rustrover"])
            }),
            ExternalEditorId::PhpStorm => find_on_path(&["phpstorm"]).or_else(|| {
                find_macos_bundle_bin(&["PhpStorm.app"], &["Contents/MacOS/phpstorm"])
            }),
            ExternalEditorId::RubyMine => find_on_path(&["rubymine"]).or_else(|| {
                find_macos_bundle_bin(&["RubyMine.app"], &["Contents/MacOS/rubymine"])
            }),
            ExternalEditorId::Rider => find_on_path(&["rider"]).or_else(|| {
                find_macos_bundle_bin(&["Rider.app"], &["Contents/MacOS/rider"])
            }),
            ExternalEditorId::Zed => find_on_path(&["zed"]).or_else(|| {
                find_macos_bundle_bin(&["Zed.app"], &["Contents/MacOS/cli"])
            }),
            ExternalEditorId::SublimeText => find_on_path(&["subl"]).or_else(|| {
                find_macos_bundle_bin(
                    &["Sublime Text.app"],
                    &["Contents/SharedSupport/bin/subl"],
                )
            }),
            ExternalEditorId::Xcode => {
                if Path::new("/Applications/Xcode.app").exists() {
                    find_on_path(&["xed"])
                } else {
                    None
                }
            }
            ExternalEditorId::Auto | ExternalEditorId::SystemDefault => None,
        }
    }

    #[cfg(target_os = "windows")]
    {
        match id {
            ExternalEditorId::Cursor => find_on_path(&["cursor"]).or_else(|| {
                find_windows_install_bin(&[
                    ("LOCALAPPDATA", r"Programs\cursor\resources\app\bin\cursor.cmd"),
                    ("LOCALAPPDATA", r"Programs\cursor\Cursor.exe"),
                ])
            }),
            ExternalEditorId::VsCode => find_on_path(&["code"]).or_else(|| {
                find_windows_install_bin(&[
                    ("LOCALAPPDATA", r"Programs\Microsoft VS Code\bin\code.cmd"),
                    ("ProgramFiles", r"Microsoft VS Code\bin\code.cmd"),
                ])
            }),
            ExternalEditorId::Antigravity => find_on_path(&["agy", "antigravity"]),
            ExternalEditorId::Windsurf => find_on_path(&["windsurf"]).or_else(|| {
                find_windows_install_bin(&[(
                    "LOCALAPPDATA",
                    r"Programs\Windsurf\bin\windsurf.cmd",
                )])
            }),
            ExternalEditorId::AndroidStudio => find_on_path(&["studio", "studio64"]).or_else(|| {
                find_windows_install_bin(&[(
                    "ProgramFiles",
                    r"Android\Android Studio\bin\studio64.exe",
                )])
            }),
            ExternalEditorId::IntelliJIdea => find_on_path(&["idea", "idea64"]),
            ExternalEditorId::WebStorm => find_on_path(&["webstorm", "webstorm64"]),
            ExternalEditorId::PyCharm => find_on_path(&["pycharm", "pycharm64"]),
            ExternalEditorId::GoLand => find_on_path(&["goland", "goland64"]),
            ExternalEditorId::CLion => find_on_path(&["clion", "clion64"]),
            ExternalEditorId::RustRover => find_on_path(&["rustrover", "rustrover64"]),
            ExternalEditorId::PhpStorm => find_on_path(&["phpstorm", "phpstorm64"]),
            ExternalEditorId::RubyMine => find_on_path(&["rubymine", "rubymine64"]),
            ExternalEditorId::Rider => find_on_path(&["rider", "rider64"]),
            ExternalEditorId::Zed => find_on_path(&["zed"]),
            ExternalEditorId::SublimeText => find_on_path(&["subl"]).or_else(|| {
                find_windows_install_bin(&[("ProgramFiles", r"Sublime Text\subl.exe")])
            }),
            ExternalEditorId::Xcode | ExternalEditorId::Auto | ExternalEditorId::SystemDefault => {
                None
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let names: &[&str] = match id {
            ExternalEditorId::Cursor => &["cursor"],
            ExternalEditorId::VsCode => &["code"],
            ExternalEditorId::Antigravity => &["agy", "antigravity"],
            ExternalEditorId::Windsurf => &["windsurf"],
            ExternalEditorId::AndroidStudio => &["studio", "android-studio"],
            ExternalEditorId::IntelliJIdea => &["idea"],
            ExternalEditorId::WebStorm => &["webstorm"],
            ExternalEditorId::PyCharm => &["pycharm"],
            ExternalEditorId::GoLand => &["goland"],
            ExternalEditorId::CLion => &["clion"],
            ExternalEditorId::RustRover => &["rustrover"],
            ExternalEditorId::PhpStorm => &["phpstorm"],
            ExternalEditorId::RubyMine => &["rubymine"],
            ExternalEditorId::Rider => &["rider"],
            ExternalEditorId::Zed => &["zed", "zeditor"],
            ExternalEditorId::SublimeText => &["subl"],
            ExternalEditorId::Xcode | ExternalEditorId::Auto | ExternalEditorId::SystemDefault => {
                &[]
            }
        };
        find_on_path(names)
    }
}

/// Detect all supported external IDEs/editors installed on this machine.
pub fn detect_installed_editors() -> Vec<DetectedEditor> {
    ExternalEditorId::DETECTABLE
        .iter()
        .filter_map(|&id| {
            detect_single_editor(id).map(|executable| DetectedEditor { id, executable })
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProjectKind {
    Android,
    Flutter,
    Apple,
    JvmGradle,
    Jvm,
    Rust,
    Go,
    Python,
    DotNetOrUnity,
    Unreal,
    CppOrEmbedded,
    Php,
    Ruby,
    WebFrontend,
    Generic,
}

impl ProjectKind {
    /// Ordered specialized IDEs preferred for this project ecosystem before falling back
    /// to the general installed-editor priority list.
    pub fn preferred_editors(self) -> &'static [ExternalEditorId] {
        match self {
            Self::Android | Self::Flutter => &[
                ExternalEditorId::AndroidStudio,
                ExternalEditorId::IntelliJIdea,
            ],
            Self::Apple => &[ExternalEditorId::Xcode],
            Self::JvmGradle => &[
                ExternalEditorId::IntelliJIdea,
                ExternalEditorId::AndroidStudio,
            ],
            Self::Jvm => &[ExternalEditorId::IntelliJIdea],
            Self::Rust => &[ExternalEditorId::RustRover, ExternalEditorId::CLion],
            Self::Go => &[ExternalEditorId::GoLand],
            Self::Python => &[ExternalEditorId::PyCharm],
            Self::DotNetOrUnity => &[ExternalEditorId::Rider],
            Self::Unreal => &[
                ExternalEditorId::Rider,
                ExternalEditorId::CLion,
                ExternalEditorId::Xcode,
            ],
            Self::CppOrEmbedded => &[ExternalEditorId::CLion],
            Self::Php => &[ExternalEditorId::PhpStorm],
            Self::Ruby => &[ExternalEditorId::RubyMine],
            Self::WebFrontend => &[ExternalEditorId::WebStorm],
            Self::Generic => &[],
        }
    }
}

fn read_file_prefix(path: &Path, max_bytes: usize) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn has_root_entry_with_ext(repo_root: &Path, exts: &[&str]) -> bool {
    let Ok(entries) = std::fs::read_dir(repo_root) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(ext) = path.extension().and_then(|e| e.to_str())
            && exts.iter().any(|want| ext.eq_ignore_ascii_case(want))
        {
            return true;
        }
    }
    false
}

fn has_root_entry_with_prefix(repo_root: &Path, prefixes: &[&str]) -> bool {
    let Ok(entries) = std::fs::read_dir(repo_root) else {
        return false;
    };
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str()
            && prefixes.iter().any(|p| name.starts_with(p))
        {
            return true;
        }
    }
    false
}

fn has_any_file(repo_root: &Path, names: &[&str]) -> bool {
    names.iter().any(|n| repo_root.join(n).exists())
}

fn is_react_native_or_expo_repo(repo_root: &Path) -> bool {
    let pkg = repo_root.join("package.json");
    if !pkg.is_file() {
        return false;
    }
    if has_root_entry_with_prefix(repo_root, &["metro.config.", "react-native.config."]) {
        return true;
    }
    if let Some(text) = read_file_prefix(&pkg, 8192)
        && (text.contains("\"react-native\"") || text.contains("\"expo\""))
    {
        return true;
    }
    false
}

fn has_gradle_files(repo_root: &Path) -> bool {
    has_any_file(
        repo_root,
        &[
            "settings.gradle",
            "settings.gradle.kts",
            "build.gradle",
            "build.gradle.kts",
        ],
    )
}

fn is_android_repo(repo_root: &Path) -> bool {
    if has_any_file(
        repo_root,
        &[
            "app/src/main/AndroidManifest.xml",
            "src/main/AndroidManifest.xml",
            "android/app/src/main/AndroidManifest.xml",
            "android/build.gradle",
            "android/build.gradle.kts",
            "android/settings.gradle",
            "android/settings.gradle.kts",
            "androidApp/build.gradle",
            "androidApp/build.gradle.kts",
        ],
    ) {
        return true;
    }
    for gradle_file in [
        "build.gradle.kts",
        "build.gradle",
        "settings.gradle.kts",
        "settings.gradle",
        "app/build.gradle.kts",
        "app/build.gradle",
    ] {
        if let Some(text) = read_file_prefix(&repo_root.join(gradle_file), 4096)
            && (text.contains("com.android.")
                || text.contains("android-application")
                || text.contains("android-library")
                || text.contains("com.android.tools.build"))
        {
            return true;
        }
    }
    false
}

/// Classify a repository by its root marker files so `Auto` mode can pick the matching IDE.
pub fn detect_project_kind(repo_root: &Path) -> ProjectKind {
    // 1. React Native / Expo repos contain both `android/` & `ios/` folders, but are authored in JS/TS.
    if is_react_native_or_expo_repo(repo_root) {
        return ProjectKind::WebFrontend;
    }

    // 2. Flutter / Dart
    if repo_root.join("pubspec.yaml").is_file() {
        return ProjectKind::Flutter;
    }

    // 3. Android (including Android Gradle & KMP with Android app)
    if is_android_repo(repo_root) {
        return ProjectKind::Android;
    }

    // 4. Apple / iOS / macOS / Swift / Objective-C
    if has_root_entry_with_ext(repo_root, &["xcworkspace", "xcodeproj"])
        || has_any_file(
            repo_root,
            &["Package.swift", "Podfile", "Project.swift", "Cartfile"],
        )
    {
        return ProjectKind::Apple;
    }

    // 5. JVM — Gradle (non-Android) vs Maven / sbt
    if has_gradle_files(repo_root) {
        return ProjectKind::JvmGradle;
    }
    if has_any_file(repo_root, &["pom.xml", "build.sbt", "mvnw"]) {
        return ProjectKind::Jvm;
    }

    // 6. Rust
    if repo_root.join("Cargo.toml").is_file() {
        return ProjectKind::Rust;
    }

    // 7. Go
    if has_any_file(repo_root, &["go.mod", "go.work"]) {
        return ProjectKind::Go;
    }

    // 8. Unreal Engine
    if has_root_entry_with_ext(repo_root, &["uproject"]) {
        return ProjectKind::Unreal;
    }

    // 9. C# / .NET / F# / Unity
    if has_root_entry_with_ext(repo_root, &["sln", "slnx", "csproj", "fsproj", "vbproj"])
        || has_any_file(repo_root, &["global.json", "Directory.Build.props"])
        || (repo_root.join("Assets").is_dir() && repo_root.join("ProjectSettings").is_dir())
    {
        return ProjectKind::DotNetOrUnity;
    }

    // 10. C / C++ / Zig / Embedded
    if has_any_file(
        repo_root,
        &[
            "CMakeLists.txt",
            "meson.build",
            "compile_commands.json",
            "platformio.ini",
            "conanfile.txt",
            "conanfile.py",
            "vcpkg.json",
            "xmake.lua",
            "build.zig",
            "configure.ac",
        ],
    ) {
        return ProjectKind::CppOrEmbedded;
    }

    // 11. Python
    if has_any_file(
        repo_root,
        &[
            "pyproject.toml",
            "requirements.txt",
            "setup.py",
            "setup.cfg",
            "Pipfile",
            "poetry.lock",
            "uv.lock",
            "manage.py",
            "environment.yml",
            "conda.yml",
        ],
    ) {
        return ProjectKind::Python;
    }

    // 12. PHP (checked before Web so Laravel/Symfony repos with package.json pick PhpStorm)
    if has_any_file(
        repo_root,
        &[
            "composer.json",
            "artisan",
            "symfony.lock",
            "wp-config.php",
            "wp-config-sample.php",
        ],
    ) {
        return ProjectKind::Php;
    }

    // 13. Ruby / Rails (checked before Web so Rails repos with package.json pick RubyMine)
    if has_any_file(repo_root, &["Gemfile", "config.ru", "Rakefile"])
        || has_root_entry_with_ext(repo_root, &["gemspec"])
    {
        return ProjectKind::Ruby;
    }

    // 14. Web / TypeScript / JavaScript / Node / Deno / Bun
    if has_any_file(
        repo_root,
        &[
            "package.json",
            "tsconfig.json",
            "jsconfig.json",
            "deno.json",
            "deno.jsonc",
            "bun.lockb",
            "bun.lock",
            "pnpm-workspace.yaml",
            "angular.json",
        ],
    ) || has_root_entry_with_prefix(
        repo_root,
        &[
            "vite.config.",
            "next.config.",
            "nuxt.config.",
            "svelte.config.",
            "astro.config.",
        ],
    ) {
        return ProjectKind::WebFrontend;
    }

    ProjectKind::Generic
}

/// Resolve the active external editor given the user's preference, installed editors, and precomputed project kind.
pub fn resolve_preferred_editor_for_kind(
    pref: ExternalEditorId,
    detected: &[DetectedEditor],
    project_kind: ProjectKind,
) -> Option<&DetectedEditor> {
    match pref {
        ExternalEditorId::SystemDefault => None,
        ExternalEditorId::Auto => {
            for &id in project_kind.preferred_editors() {
                if let Some(found) = detected.iter().find(|e| e.id == id) {
                    return Some(found);
                }
            }
            detected.first()
        }
        explicit => detected
            .iter()
            .find(|e| e.id == explicit)
            .or_else(|| detected.first()),
    }
}

/// Resolve the active external editor given the user's preference, installed editors, and repository hint.
#[cfg(test)]
pub fn resolve_preferred_editor<'a>(
    pref: ExternalEditorId,
    detected: &'a [DetectedEditor],
    repo_root: Option<&Path>,
) -> Option<&'a DetectedEditor> {
    let kind = if pref == ExternalEditorId::Auto {
        repo_root.map(detect_project_kind).unwrap_or(ProjectKind::Generic)
    } else {
        ProjectKind::Generic
    };
    resolve_preferred_editor_for_kind(pref, detected, kind)
}

/// Build CLI arguments for jumping directly to `(line, col)` in the given editor.
pub fn build_editor_args(
    id: ExternalEditorId,
    file_path: &Path,
    line: Option<usize>,
    col: Option<usize>,
) -> Vec<String> {
    let clean = strip_windows_verbatim_prefix(file_path.to_path_buf());
    let path_str = clean.to_string_lossy().into_owned();
    let line_1 = line.filter(|&l| l > 0);
    let col_1 = col.filter(|&c| c > 0);

    if id.is_vscode_family() {
        if let Some(l) = line_1 {
            let loc = match col_1 {
                Some(c) => format!("{path_str}:{l}:{c}"),
                None => format!("{path_str}:{l}"),
            };
            vec!["--goto".to_string(), loc]
        } else {
            vec![path_str]
        }
    } else if id.is_jetbrains_family() {
        let mut args = Vec::new();
        if let Some(l) = line_1 {
            args.push("--line".to_string());
            args.push(l.to_string());
            if let Some(c) = col_1 {
                args.push("--column".to_string());
                args.push(c.to_string());
            }
        }
        args.push(path_str);
        args
    } else if matches!(id, ExternalEditorId::Zed | ExternalEditorId::SublimeText) {
        if let Some(l) = line_1 {
            let loc = match col_1 {
                Some(c) => format!("{path_str}:{l}:{c}"),
                None => format!("{path_str}:{l}"),
            };
            vec![loc]
        } else {
            vec![path_str]
        }
    } else if id == ExternalEditorId::Xcode {
        let mut args = Vec::new();
        if let Some(l) = line_1 {
            args.push("--line".to_string());
            args.push(l.to_string());
        }
        args.push(path_str);
        args
    } else {
        vec![path_str]
    }
}

/// Launch the chosen external IDE/editor at `(file_path, line, col)`, or fall back to OS default app.
pub fn open_file_in_editor(
    editor: Option<&DetectedEditor>,
    file_path: &Path,
    line: Option<usize>,
    col: Option<usize>,
) -> Result<String> {
    let clean_file = strip_windows_verbatim_prefix(file_path.to_path_buf());
    if let Some(ed) = editor {
        let args = build_editor_args(ed.id, &clean_file, line, col);
        #[cfg(target_os = "windows")]
        let is_batch = ed
            .executable
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
        #[cfg(not(target_os = "windows"))]
        let is_batch = false;

        let mut cmd = if is_batch {
            let mut c = Command::new("cmd");
            c.args(["/C"]).arg(&ed.executable);
            c
        } else {
            Command::new(&ed.executable)
        };
        configure_no_window(&mut cmd);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to launch {}", ed.id.display_name()))?;
        return Ok(ed.id.display_name().to_string());
    }

    // System default fallback
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(&clean_file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to open file with macOS default app")?;
    }
    #[cfg(target_os = "windows")]
    {
        let win_str = clean_file.to_string_lossy().replace('/', "\\");
        let mut cmd = Command::new("cmd");
        configure_no_window(&mut cmd);
        cmd.args(["/C", "start", ""])
            .arg(&win_str)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to open file with Windows default app")?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Command::new("xdg-open")
            .arg(&clean_file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to open file with xdg-open")?;
    }
    Ok(ExternalEditorId::SystemDefault.display_name().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_key_roundtrip_all_editors() {
        for id in [
            ExternalEditorId::Auto,
            ExternalEditorId::Cursor,
            ExternalEditorId::VsCode,
            ExternalEditorId::Antigravity,
            ExternalEditorId::Windsurf,
            ExternalEditorId::AndroidStudio,
            ExternalEditorId::IntelliJIdea,
            ExternalEditorId::WebStorm,
            ExternalEditorId::PyCharm,
            ExternalEditorId::GoLand,
            ExternalEditorId::CLion,
            ExternalEditorId::RustRover,
            ExternalEditorId::PhpStorm,
            ExternalEditorId::RubyMine,
            ExternalEditorId::Rider,
            ExternalEditorId::Zed,
            ExternalEditorId::SublimeText,
            ExternalEditorId::Xcode,
            ExternalEditorId::SystemDefault,
        ] {
            assert_eq!(ExternalEditorId::from_config_key(id.config_key()), id);
        }
    }

    #[test]
    fn detect_project_kind_covers_major_ecosystems_and_disambiguation() {
        let base = std::env::temp_dir().join(format!(
            "gitty-project-kind-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);

        let make_dir = |name: &str| {
            let p = base.join(name);
            std::fs::create_dir_all(&p).unwrap();
            p
        };

        // Android Gradle (with Android plugin) -> Android
        let android = make_dir("android-app");
        std::fs::write(
            android.join("build.gradle.kts"),
            "plugins { id(\"com.android.application\") }",
        )
        .unwrap();
        assert_eq!(detect_project_kind(&android), ProjectKind::Android);

        // Non-Android Gradle (e.g. Spring Boot) -> JvmGradle
        let spring = make_dir("spring-gradle");
        std::fs::write(spring.join("settings.gradle.kts"), "rootProject.name = \"api\"").unwrap();
        assert_eq!(detect_project_kind(&spring), ProjectKind::JvmGradle);

        // Maven -> Jvm
        let maven = make_dir("maven-app");
        std::fs::write(maven.join("pom.xml"), "<project/>").unwrap();
        assert_eq!(detect_project_kind(&maven), ProjectKind::Jvm);

        // Flutter -> Flutter (even with android/ + ios/)
        let flutter = make_dir("flutter-app");
        std::fs::write(flutter.join("pubspec.yaml"), "name: demo").unwrap();
        std::fs::create_dir_all(flutter.join("android")).unwrap();
        std::fs::write(flutter.join("android/build.gradle"), "").unwrap();
        assert_eq!(detect_project_kind(&flutter), ProjectKind::Flutter);

        // React Native (has package.json + metro.config.js + android/ + ios/) -> WebFrontend
        let rn = make_dir("rn-app");
        std::fs::write(rn.join("package.json"), r#"{"dependencies":{"react-native":"0.76"}}"#)
            .unwrap();
        std::fs::write(rn.join("metro.config.js"), "").unwrap();
        std::fs::create_dir_all(rn.join("android")).unwrap();
        std::fs::write(rn.join("android/build.gradle"), "").unwrap();
        assert_eq!(detect_project_kind(&rn), ProjectKind::WebFrontend);

        // Apple / Xcode
        let ios = make_dir("ios-app");
        std::fs::create_dir_all(ios.join("Demo.xcodeproj")).unwrap();
        assert_eq!(detect_project_kind(&ios), ProjectKind::Apple);

        // Rust
        let rust = make_dir("rust-app");
        std::fs::write(rust.join("Cargo.toml"), "[package]").unwrap();
        assert_eq!(detect_project_kind(&rust), ProjectKind::Rust);

        // Go
        let golang = make_dir("go-app");
        std::fs::write(golang.join("go.mod"), "module example.com/demo").unwrap();
        assert_eq!(detect_project_kind(&golang), ProjectKind::Go);

        // Python
        let py = make_dir("py-app");
        std::fs::write(py.join("pyproject.toml"), "[project]").unwrap();
        assert_eq!(detect_project_kind(&py), ProjectKind::Python);

        // PHP Laravel (composer.json + package.json) -> Php, not WebFrontend
        let php = make_dir("laravel-app");
        std::fs::write(php.join("composer.json"), "{}").unwrap();
        std::fs::write(php.join("package.json"), "{}").unwrap();
        assert_eq!(detect_project_kind(&php), ProjectKind::Php);

        // Ruby Rails (Gemfile + package.json) -> Ruby
        let ruby = make_dir("rails-app");
        std::fs::write(ruby.join("Gemfile"), "source 'https://rubygems.org'").unwrap();
        std::fs::write(ruby.join("package.json"), "{}").unwrap();
        assert_eq!(detect_project_kind(&ruby), ProjectKind::Ruby);

        // Unity -> DotNetOrUnity
        let unity = make_dir("unity-game");
        std::fs::create_dir_all(unity.join("Assets")).unwrap();
        std::fs::create_dir_all(unity.join("ProjectSettings")).unwrap();
        assert_eq!(detect_project_kind(&unity), ProjectKind::DotNetOrUnity);

        // C/C++ CMake -> CppOrEmbedded
        let cpp = make_dir("cpp-lib");
        std::fs::write(cpp.join("CMakeLists.txt"), "cmake_minimum_required(VERSION 3.20)").unwrap();
        assert_eq!(detect_project_kind(&cpp), ProjectKind::CppOrEmbedded);

        // Pure Web -> WebFrontend
        let web = make_dir("web-app");
        std::fs::write(web.join("package.json"), r#"{"name":"web"}"#).unwrap();
        assert_eq!(detect_project_kind(&web), ProjectKind::WebFrontend);

        // Empty / Generic -> Generic
        let plain = make_dir("notes");
        std::fs::write(plain.join("README.md"), "# Notes").unwrap();
        assert_eq!(detect_project_kind(&plain), ProjectKind::Generic);

        // Verify Tier 1 -> Tier 2 fallback when specialized IDE isn't installed
        let only_cursor_and_as = vec![
            DetectedEditor {
                id: ExternalEditorId::Cursor,
                executable: PathBuf::from("/usr/local/bin/cursor"),
            },
            DetectedEditor {
                id: ExternalEditorId::AndroidStudio,
                executable: PathBuf::from("/Applications/Android Studio.app/Contents/MacOS/studio"),
            },
        ];
        // Go repo with no GoLand installed falls back cleanly to Cursor (Tier 2 #1)
        assert_eq!(
            resolve_preferred_editor(ExternalEditorId::Auto, &only_cursor_and_as, Some(&golang))
                .unwrap()
                .id,
            ExternalEditorId::Cursor
        );
        // Android repo picks Android Studio (Tier 1)
        assert_eq!(
            resolve_preferred_editor(ExternalEditorId::Auto, &only_cursor_and_as, Some(&android))
                .unwrap()
                .id,
            ExternalEditorId::AndroidStudio
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn build_editor_args_formats_line_and_column_per_ide_family() {
        let p = Path::new("/tmp/src/main.rs");

        assert_eq!(
            build_editor_args(ExternalEditorId::Cursor, p, Some(42), Some(7)),
            vec!["--goto", "/tmp/src/main.rs:42:7"]
        );
        assert_eq!(
            build_editor_args(ExternalEditorId::VsCode, p, Some(42), None),
            vec!["--goto", "/tmp/src/main.rs:42"]
        );
        assert_eq!(
            build_editor_args(ExternalEditorId::AndroidStudio, p, Some(120), Some(4)),
            vec!["--line", "120", "--column", "4", "/tmp/src/main.rs"]
        );
        assert_eq!(
            build_editor_args(ExternalEditorId::IntelliJIdea, p, Some(120), None),
            vec!["--line", "120", "/tmp/src/main.rs"]
        );
        assert_eq!(
            build_editor_args(ExternalEditorId::Zed, p, Some(15), Some(2)),
            vec!["/tmp/src/main.rs:15:2"]
        );
        assert_eq!(
            build_editor_args(ExternalEditorId::Xcode, p, Some(88), Some(3)),
            vec!["--line", "88", "/tmp/src/main.rs"]
        );
        // Zero/None line falls back to plain path
        assert_eq!(
            build_editor_args(ExternalEditorId::Cursor, p, Some(0), None),
            vec!["/tmp/src/main.rs"]
        );
    }

    #[test]
    fn auto_resolution_prefers_android_studio_for_gradle_projects() {
        let tmp = std::env::temp_dir().join(format!(
            "gitty-editor-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("settings.gradle.kts"), "").unwrap();

        let detected = vec![
            DetectedEditor {
                id: ExternalEditorId::Cursor,
                executable: PathBuf::from("/usr/local/bin/cursor"),
            },
            DetectedEditor {
                id: ExternalEditorId::AndroidStudio,
                executable: PathBuf::from("/Applications/Android Studio.app/Contents/MacOS/studio"),
            },
        ];

        // Auto on Gradle repo chooses Android Studio
        let picked =
            resolve_preferred_editor(ExternalEditorId::Auto, &detected, Some(tmp.as_path()))
                .unwrap();
        assert_eq!(picked.id, ExternalEditorId::AndroidStudio);

        // Explicit user preference always overrides Auto heuristic
        let explicit =
            resolve_preferred_editor(ExternalEditorId::Cursor, &detected, Some(tmp.as_path()))
                .unwrap();
        assert_eq!(explicit.id, ExternalEditorId::Cursor);

        // SystemDefault resolves to None (OS fallback)
        assert!(
            resolve_preferred_editor(
                ExternalEditorId::SystemDefault,
                &detected,
                Some(tmp.as_path()),
            )
            .is_none()
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
