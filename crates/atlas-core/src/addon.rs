//! Add-ons: `.rhai` files in a folder, each one a command for the menu and
//! the F3 search. Name and description come from the comment lines at the
//! top of the file:
//!
//! ```text
//! // name: Row of Cubes
//! // description: Adds five cubes in a row.
//! // author: Someone
//! // version: 1.0
//! // permissions: files
//! ```

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Addon {
    /// File name without extension; the stable key saved in preferences.
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub description: String,
    pub author: String,
    pub version: String,
    /// Declares it wants files outside the project folder (needs a user grant).
    pub wants_files: bool,
    pub source: String,
}

/// Read the `// key: value` lines at the top of a script.
pub fn parse(id: &str, path: PathBuf, source: String) -> Addon {
    let mut a = Addon {
        id: id.to_string(),
        path,
        name: id.replace(['_', '-'], " "),
        description: String::new(),
        author: String::new(),
        version: String::new(),
        wants_files: false,
        source,
    };
    for line in a.source.clone().lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let Some(rest) = t.strip_prefix("//") else { break };
        let Some((k, v)) = rest.trim().trim_start_matches('@').split_once(':') else { continue };
        let v = v.trim().to_string();
        match k.trim().to_lowercase().as_str() {
            "name" if !v.is_empty() => a.name = v,
            "description" => a.description = v,
            "author" => a.author = v,
            "version" => a.version = v,
            "permissions" => a.wants_files = v.to_lowercase().split([',', ' ']).any(|p| p == "files"),
            _ => {}
        }
    }
    a
}

/// All add-ons in `dir`, sorted by name. A missing folder is just "none".
pub fn scan(dir: &Path) -> Vec<Addon> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Addon> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension()?.to_str()? != "rhai" {
                return None;
            }
            let src = std::fs::read_to_string(&p).ok()?;
            let id = p.file_stem()?.to_str()?.to_string();
            Some(parse(&id, p, src))
        })
        .collect();
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

/// Characters that are safe in a file name.
pub fn file_stem(name: &str) -> String {
    let s: String = name.trim().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if s.is_empty() { "script".into() } else { s }
}

pub const EXAMPLE: &str = include_str!("../../../docs/addons/row_of_cubes.rhai");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_is_parsed() {
        let a = parse("row_of_cubes", PathBuf::new(), "// name: Row\n// @description: Five cubes\n\n// permissions: files, x\nprint(1);\n// name: ignored".into());
        assert_eq!((a.name.as_str(), a.description.as_str(), a.wants_files), ("Row", "Five cubes", true));
        let b = parse("my_tool", PathBuf::new(), "print(1);".into());
        assert_eq!(b.name, "my tool");
        assert!(!b.wants_files);
    }

    #[test]
    fn scans_a_folder() {
        let dir = std::env::temp_dir().join(format!("atlas-addon-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.rhai"), "// name: B\n").unwrap();
        std::fs::write(dir.join("a.rhai"), "// name: A\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let v = scan(&dir);
        assert_eq!(v.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        assert!(scan(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn example_runs() {
        let a = parse("row_of_cubes", PathBuf::new(), EXAMPLE.into());
        assert!(!a.description.is_empty());
        let o = crate::script::run(&a.source, &crate::scene::Scene::default(), &[], 1.0, &Default::default(), &mut Default::default(), false);
        assert_eq!(o.error, None);
        assert_eq!(o.scene.objects.len(), 5);
    }

    #[test]
    fn all_documented_examples_run() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/addons");
        let found = scan(&dir);
        assert!(found.len() >= 3);
        for a in found {
            let scene = crate::scene::Scene::startup();
            let sel: Vec<_> = scene.objects.iter().map(|o| o.id).collect();
            let o = crate::script::run(&a.source, &scene, &sel, 1.0, &Default::default(), &mut Default::default(), false);
            assert_eq!(o.error, None, "{}", a.name);
            assert!(!a.description.is_empty());
        }
    }
}
