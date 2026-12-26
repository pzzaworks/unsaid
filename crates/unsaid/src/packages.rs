//! Reads the files in which a project lists the packages it takes from outside.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static JSON: LazyLock<Regex> = LazyLock::new(|| regex(r#""((?:[^"\\\n]|\\.)*)"|[{}\[\]:,\n]"#));
static HEADER: LazyLock<Regex> = LazyLock::new(|| regex(r"^\[+([^\[\]]+)\]+$"));
static KEY: LazyLock<Regex> = LazyLock::new(|| regex(r#""([^"]*)"|'([^']*)'|([\w-]+)"#));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| regex(r#""([^"]*)"|'([^']*)'"#));
static BRACES: LazyLock<Regex> = LazyLock::new(|| regex(r"\{[^{}]*\}"));
static RENAMED: LazyLock<Regex> = LazyLock::new(|| regex(r#"\bpackage\s*=\s*["']([^"']+)["']"#));
static NAME: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*([A-Za-z0-9][\w.-]*)"));
static EGG: LazyLock<Regex> = LazyLock::new(|| regex(r"#egg=([\w.-]+)"));
static MODULE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:require\s+)?([\w-]+\.[\w./~-]+)\s+v\d"));
static MAJOR: LazyLock<Regex> = LazyLock::new(|| regex(r"/v\d+$"));
static GEM: LazyLock<Regex> = LazyLock::new(|| regex(r#"^\s*gem[\s(]+["']([^"']+)["']"#));
/// `"httpx>=0.27"`, wherever it stands: a tool may print only a part of the file.
static REQUIREMENT: LazyLock<Regex> = LazyLock::new(|| regex(r#""([A-Za-z][\w.-]*)(?:\[[^\]]*\])?\s*[<>=~!]=[^"]*""#));
static INSTALL: LazyLock<Regex> =
    LazyLock::new(|| regex(r"\b(?:(?:npm|pnpm|yarn|bun)\s+(?:add|install|i)|cargo\s+add|(?:uv|poetry)\s+add|pip3?\s+install)\b([^\n;&|]*)"));

/// A package in a list, with the line it stands on.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub name: String,
    pub line: usize,
    /// It is a part of the project itself.
    own: bool,
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The manifests that a review reads for new packages.
pub fn is_manifest(path: &str) -> bool {
    MANIFESTS.contains(&file_name(path))
}

pub const MANIFESTS: [&str; 3] = ["package.json", "Cargo.toml", "pyproject.toml"];

fn is_requirements(path: &str) -> bool {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let name = name.to_lowercase();
    [".txt", ".in"].iter().filter_map(|end| name.strip_suffix(end)).any(|name| name.starts_with("requirements") || name.ends_with("requirements") || file_name(folder) == "requirements")
}

/// Whether a file lists packages in a way that is read here.
pub fn is_list(path: &str) -> bool {
    is_manifest(path) || is_requirements(path) || matches!(file_name(path), "go.mod" | "Gemfile" | "composer.json" | "Pipfile")
}

/// Whether a file lists packages in a way that is not read here.
pub fn is_unread(path: &str) -> bool {
    const NAMES: [&str; 17] = [
        "pom.xml", "build.gradle", "build.gradle.kts", "libs.versions.toml", "build.sbt", "Package.swift", "Podfile", "pubspec.yaml", "mix.exs", "rebar.config", "setup.py", "setup.cfg", "environment.yml",
        "deno.json", "deno.jsonc", "conanfile.txt", "vcpkg.json",
    ];
    let name = file_name(path);
    NAMES.contains(&name) || [".csproj", ".fsproj", ".vbproj", ".gemspec", ".cabal"].iter().any(|end| name.ends_with(end)) || name == "Directory.Packages.props"
}

/// Two spellings of one package: pip and Cargo take `-` and `_` for the same.
pub fn same(a: &str, b: &str) -> bool {
    let plain = |c: char| if matches!(c, '_' | '.') { '-' } else { c.to_ascii_lowercase() };
    a.chars().map(plain).eq(b.chars().map(plain))
}

/// Every package a file lists, under each name it goes by.
pub fn listed(path: &str, text: &str) -> Vec<Listed> {
    match file_name(path) {
        name @ ("package.json" | "composer.json") => json(text, name == "composer.json"),
        name @ ("Cargo.toml" | "pyproject.toml" | "Pipfile") => toml(text, name == "Pipfile"),
        "go.mod" => rows(text, |line| {
            let module = MODULE.captures(line.trim()).filter(|_| !line.contains("// indirect")).map(|hit| hit[1].to_owned());
            // Go puts the major version into the path.
            module.into_iter().flat_map(|name| [MAJOR.replace(&name, "").into_owned(), name]).collect()
        }),
        "Gemfile" => rows(text, |line| GEM.captures(line).map(|hit| hit[1].to_owned()).into_iter().collect()),
        _ => rows(text, |line| {
            let bare = line.split(" #").next().unwrap_or(line);
            let option = bare.trim_start().starts_with(['-', '#']) || bare.contains("://") && !bare.contains('@');
            EGG.captures(line).or_else(|| NAME.captures(bare).filter(|_| !option)).map(|hit| hit[1].to_owned()).into_iter().collect()
        }),
    }
}

fn rows(text: &str, names: impl Fn(&str) -> Vec<String>) -> Vec<Listed> {
    text.lines().enumerate().flat_map(|(at, line)| names(line).into_iter().map(move |name| Listed { name, line: at + 1, own: false })).collect()
}

/// The packages a manifest takes from outside, each with its line.
pub fn packages(path: &str, manifest: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for package in listed(path, manifest).into_iter().filter(|package| !package.own) {
        out.entry(package.name).or_insert(package.line);
    }
    out
}

/// The packages in a text that may be a part of any manifest.
pub fn mentioned(text: &str) -> impl Iterator<Item = String> {
    let whole = MANIFESTS.into_iter().flat_map(|name| packages(name, text).into_keys());
    whole.chain(REQUIREMENT.captures_iter(text).map(|hit| hit[1].to_owned()))
}

/// The packages a shell command installs into a project.
pub fn installs(command: &str) -> Vec<String> {
    const VALUED: [&str; 11] = ["-F", "--filter", "--features", "-p", "--package", "-C", "--prefix", "--dir", "--cwd", "--index-url", "--group"];
    let mut out = Vec::new();
    for hit in INSTALL.captures_iter(command) {
        let mut words = hit[1].split_whitespace();
        while let Some(word) = words.next() {
            if word.starts_with('-') {
                if VALUED.contains(&word) {
                    words.next();
                }
                continue;
            }
            let word = word.trim_matches(['"', '\'']);
            let bare = match word.char_indices().skip(1).find(|(_, c)| matches!(c, '@' | '<' | '>' | '=' | '~' | '!' | '[')) {
                Some((at, _)) => &word[..at],
                None => word,
            };
            let named = bare.starts_with('@') || !bare.contains('/');
            if named && !bare.starts_with('.') && bare.chars().all(|c| c.is_ascii_alphanumeric() || "@/-_.".contains(c)) && !bare.is_empty() {
                out.push(bare.to_owned());
            }
        }
    }
    out
}

/// Reads the blocks whose key ends in `dependencies`, however they are laid
/// out. The text may be a part of a file.
fn json(text: &str, composer: bool) -> Vec<Listed> {
    let block = |key: &str| if composer { matches!(key, "require" | "require-dev") } else { key.to_lowercase().ends_with("dependencies") };
    // Composer lists the platform it runs on beside the packages.
    let outside = |name: &str| !composer || name.contains('/');
    let mut out = Vec::new();
    let mut line = 1;
    let mut depth = 0i32;
    let mut inside: Option<i32> = None;
    // The last text, and the key whose value comes next.
    let mut last: Option<(&str, usize)> = None;
    let mut key: Option<(&str, usize)> = None;
    for token in JSON.captures_iter(text) {
        match &token[0] {
            "\n" => line += 1,
            ":" => key = last.take(),
            "{" => {
                depth += 1;
                if key.take().is_some_and(|(name, _)| block(name)) {
                    inside = Some(depth);
                }
            }
            "}" => {
                inside = inside.filter(|block| *block != depth);
                depth -= 1;
            }
            "[" | "]" | "," => key = None,
            _ => {
                let value = token.get(1).map_or("", |text| text.as_str());
                match key.take() {
                    Some((name, line)) if inside == Some(depth) && outside(name) => {
                        let own = ["workspace:", "file:", "link:", "portal:"].iter().any(|mark| value.starts_with(mark));
                        out.push(Listed { name: name.to_owned(), line, own });
                        // `"z": "npm:zod@4"` is zod under another name.
                        let real = value.strip_prefix("npm:").map(|real| real.rfind('@').filter(|at| *at > 0).map_or(real, |at| &real[..at]));
                        out.extend(real.map(|name| Listed { name: name.to_owned(), line, own }));
                    }
                    Some(_) => {}
                    None => last = Some((value, line)),
                }
            }
        }
    }
    out
}

/// A line of TOML without the comment behind it.
fn uncommented(line: &str) -> &str {
    let mut quote = None;
    for (at, c) in line.char_indices() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if c == '#' => return &line[..at],
            None => {}
        }
    }
    line
}

fn keys(path: &str) -> Vec<String> {
    KEY.captures_iter(path).filter_map(|hit| Some(hit.iter().skip(1).flatten().next()?.as_str().to_owned())).collect()
}

/// The names in `["httpx>=0.27", 'rich']`.
fn requirements(list: &str) -> Vec<String> {
    let list = BRACES.replace_all(list, "");
    QUOTED.captures_iter(&list).filter_map(|hit| NAME.captures(hit.iter().skip(1).flatten().next()?.as_str()).map(|name| name[1].to_owned())).collect()
}

fn toml(text: &str, pipfile: bool) -> Vec<Listed> {
    let block = |key: &String| key.to_lowercase().ends_with("dependencies") || key == "dependency-groups" || (pipfile && key.ends_with("packages"));
    let mut out: Vec<Listed> = Vec::new();
    let mut section = Vec::new();
    let mut open = false;
    for (at, line) in text.lines().enumerate() {
        let bare = uncommented(line).trim();
        let package = |name: String, own| Listed { name, line: at + 1, own };
        let closes = |list: &str| QUOTED.replace_all(list, "").contains(']');
        if open {
            out.extend(requirements(bare).into_iter().map(|name| package(name, false)));
            open = !closes(bare);
            continue;
        }
        if let Some(header) = HEADER.captures(bare) {
            section = keys(&header[1]);
            // `[dependencies.serde]`; what a group holds is a list.
            if let Some(name) = section.iter().position(block).filter(|at| !section[*at].contains("optional") && section[*at] != "dependency-groups").and_then(|at| section.get(at + 1)) {
                out.push(package(name.clone(), false));
            }
            continue;
        }
        let Some((key, value)) = bare.split_once('=') else { continue };
        let path: Vec<String> = section.iter().cloned().chain(keys(key)).collect();
        let value = value.trim();
        let below = match path.iter().position(block) {
            Some(at) => path.len() - at - 1,
            None if path == ["build-system", "requires"] => 0,
            None => continue,
        };
        let own = value.contains("path =") || value.contains("path=") || value.contains("workspace");
        match below {
            0 | 1 if value.starts_with('[') => {
                out.extend(requirements(value).into_iter().map(|name| package(name, false)));
                open = !closes(value);
            }
            0 => {
                // `dependencies = { serde = "1" }`
                let inner = value.trim_start_matches('{').trim_end_matches('}');
                let inner = QUOTED.replace_all(&BRACES.replace_all(inner, ""), "").into_owned();
                out.extend(inner.split(',').filter_map(|part| part.split_once('=')).flat_map(|(key, _)| keys(key)).map(|name| package(name, false)));
            }
            // Poetry names the language among the packages.
            1 if path.iter().any(|key| key == "poetry") && path.last().is_some_and(|name| name == "python") => {}
            1 => {
                out.extend(path.last().map(|name| package(name.clone(), own)));
                out.extend(RENAMED.captures(value).map(|hit| package(hit[1].to_owned(), own)));
            }
            _ => {
                let name = &path[path.len() - below];
                match path.last().map(String::as_str) {
                    Some("path" | "workspace") => out.iter_mut().filter(|package| package.name == *name).for_each(|package| package.own = true),
                    Some("package") => out.extend(QUOTED.captures(value).map(|hit| package(hit.iter().skip(1).flatten().next().map_or("", |name| name.as_str()).to_owned(), false))),
                    // `serde.version = "1"`
                    _ if !out.iter().any(|package| package.name == *name) => out.push(package(name.clone(), false)),
                    _ => {}
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(path: &str, text: &str) -> Vec<String> {
        listed(path, text).into_iter().map(|package| format!("{} {}", package.name, package.line)).collect()
    }

    #[test]
    fn a_manifest_is_read_however_it_is_laid_out() {
        for text in ["{ \"name\": \"a\", \"dependencies\": { \"zod\": \"^4\" } }", "{\"dependencies\":{\"zod\":\"4\",\"b\":\"1\"},\"scripts\":{\"build\":\"zod\"}}", "{\n  \"devDependencies\":\n  {\n    \"zod\": \"^4\"\n  }\n}\n", "\"dependencies\": {\n    \"zod\": \"4\""] {
            assert!(packages("package.json", text).contains_key("zod"), "{text}");
        }
        let manifest = "{\n  \"name\": \"zod\",\n  \"scripts\": { \"zod\": \"zod\" },\n  \"overrides\": { \"zod\": \"4\" },\n  \"files\": [\"zod\"],\n  \"dependencies\": {\n    \"own\": \"workspace:*\",\n    \"z\": \"npm:@scope/z@4\"\n  }\n}\n";
        assert_eq!(names("package.json", manifest), ["own 7", "z 8", "@scope/z 8"]);
        assert_eq!(packages("package.json", manifest).into_keys().collect::<Vec<_>>(), ["@scope/z", "z"]);
        assert_eq!(names("composer.json", "{\"require\": {\"php\": \">=8\", \"a/b\": \"1\"}}"), ["a/b 1"]);
    }

    #[test]
    fn tables_and_lists_are_read_in_toml() {
        let cargo = "[package]\nname = \"x\"\n[dependencies]\nregex = \"1\" # why\nown = { path = \"../own\" }\njson = { package = \"serde_json\", version = \"1\" }\nlog.version = \"0.4\"\n[dependencies.serde]\nversion = \"1\"\nfeatures = [\"derive\"]\n[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n[dev-dependencies.near]\npath = \"../near\"\n[features]\ndefault = [\"std\"]\n";
        assert_eq!(names("Cargo.toml", cargo), ["regex 4", "own 5", "json 6", "serde_json 6", "log 7", "serde 8", "libc 12", "near 13"]);
        assert_eq!(packages("Cargo.toml", cargo).into_keys().collect::<Vec<_>>(), ["json", "libc", "log", "regex", "serde", "serde_json"]);
        let project = "[build-system]\nrequires = [\"hatchling\"]\n[project]\nname = \"a\"\nkeywords = [\"b\"]\ndependencies = [\n  \"requests\", # not \"old\"\n  'httpx[http2]>=0.27',\n  \"rich>2,<3\"]\n[project.optional-dependencies]\ndev = [\"pytest\"]\n[dependency-groups]\nlint = [\"ruff\", {include-group = \"dev\"}]\n[tool.poetry.dependencies]\npython = \"^3.12\"\nflask = \"^3\"\n";
        assert_eq!(names("pyproject.toml", project), ["hatchling 2", "requests 7", "httpx 8", "rich 9", "pytest 11", "ruff 13", "flask 16"]);
        assert_eq!(names("Pipfile", "[packages]\nrequests = \"*\"\n[requires]\npython_version = \"3\"\n"), ["requests 2"]);
    }

    #[test]
    fn other_lists_name_packages_too() {
        assert_eq!(names("requirements-dev.txt", "# old==1\n-r base.txt\nrequests==2.31 # why\nPyYAML\n-e git+https://example.com/a.git#egg=kit\nkey @ https://example.com/key.zip\nhttps://example.com/a.whl\n"), ["requests 3", "PyYAML 4", "kit 5", "key 6"]);
        assert_eq!(names("go.mod", "module example.com/a\ngo 1.22\nrequire example.com/x/y v1.0.0\nrequire (\n\texample.com/z/v2 v2.1.0\n\texample.com/deep v1.0.0 // indirect\n)\n"), ["example.com/x/y 3", "example.com/x/y 3", "example.com/z 5", "example.com/z/v2 5"]);
        assert_eq!(names("Gemfile", "source 'https://example.com'\ngem \"rails\", \"~> 7\"\n# gem \"puma\"\n"), ["rails 2"]);
        assert!(is_list("api/requirements/dev.txt") && !is_list("robots.txt") && is_unread("app/build.gradle") && !is_unread("package.json"));
        assert!(same("left_pad", "left-pad") && same("PyYAML", "pyyaml") && !same("zod", "zod2"));
    }

    #[test]
    fn a_part_of_a_manifest_is_known_too() {
        assert!(mentioned("  \"httpx>=0.27\",\n").any(|name| name == "httpx"));
        assert!(mentioned("[dependencies]\nserde = \"1\"\n").any(|name| name == "serde"));
    }

    #[test]
    fn installed_packages_are_named_without_versions_and_flags() {
        assert_eq!(installs("cd web && pnpm --version; pnpm add -D zod@4 @scope/kit@1.2 --filter web && npm install"), ["zod", "@scope/kit"]);
        assert_eq!(installs("cargo add serde --features derive; pip install \"httpx>=0.27\" ./local"), ["serde", "httpx"]);
    }
}
