//! Guards documentation dependency snippets against version drift.
//!
//! A major-only requirement (`"0"` before 1.0, `"1"` after) stays compatible
//! with every release, so copy-pasted snippets do not go stale when
//! release-plz bumps the workspace version.

use std::fs;
use std::path::Path;

use semver::{Version, VersionReq};

const DOC_FILES: &[&str] = &[
    "README.md",
    "README.zh-CN.md",
    "crates/statengine/README.md",
    "docs/README.md",
    "docs/README.zh-CN.md",
    "docs/guide.md",
    "docs/guide.zh-CN.md",
    "docs/api.md",
    "docs/api.zh-CN.md",
    "docs/adapters.md",
    "docs/adapters.zh-CN.md",
];

#[test]
fn documented_statengine_requirements_stay_compatible_with_the_workspace_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !root.join("docs/guide.md").is_file() {
        // The published facade crate does not ship the workspace docs.
        return;
    }

    let workspace_version = Version::parse(env!("CARGO_PKG_VERSION")).expect("workspace version");
    let mut found = 0usize;

    for relative in DOC_FILES {
        let path = root.join(relative);
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));

        for (index, line) in text.lines().enumerate() {
            let Some(requirement) = statengine_requirement(line) else {
                continue;
            };
            found += 1;

            let parsed = VersionReq::parse(requirement).unwrap_or_else(|error| {
                panic!(
                    "{}:{}: invalid requirement `{requirement}`: {error}",
                    path.display(),
                    index + 1
                )
            });
            let comparator = parsed
                .comparators
                .first()
                .unwrap_or_else(|| panic!("{}:{}: empty requirement", path.display(), index + 1));

            assert!(
                comparator.minor.is_none(),
                "{}:{}: `{requirement}` pins a minor version; use the major-only \
                 requirement `{}`",
                path.display(),
                index + 1,
                workspace_version.major
            );
            assert!(
                comparator.patch.is_none(),
                "{}:{}: `{requirement}` pins a patch version; use the major-only \
                 requirement `{}`",
                path.display(),
                index + 1,
                workspace_version.major
            );
            assert!(
                parsed.matches(&workspace_version),
                "{}:{}: `{requirement}` does not match workspace version {workspace_version}",
                path.display(),
                index + 1
            );
        }
    }

    assert!(
        found > 0,
        "no `statengine = ...` snippets found; update DOC_FILES"
    );
}

fn statengine_requirement(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("statengine")?;
    if rest.starts_with('-') || rest.starts_with('_') {
        return None;
    }
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();

    if let Some(rest) = rest.strip_prefix('"') {
        return rest.split('"').next();
    }

    let rest = rest.strip_prefix('{')?;
    let (_, rest) = rest.split_once("version")?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    rest.split('"').next()
}
