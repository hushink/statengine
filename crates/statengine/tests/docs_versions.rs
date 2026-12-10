//! Guards documentation install snippets against version drift.
//!
//! Install snippets use `cargo add statengine ...` without a version, so Cargo
//! always selects the latest compatible release. Dependency literals or a
//! version pinned on `cargo add` would go stale after a release.

use std::fs;
use std::path::Path;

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
fn documentation_installs_statengine_without_pinning_a_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !root.join("docs/guide.md").is_file() {
        // The published facade crate does not ship the workspace docs.
        return;
    }

    let mut cargo_add = 0usize;
    for relative in DOC_FILES {
        let path = root.join(relative);
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));

        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim();

            if let Some(rest) = trimmed.strip_prefix("statengine")
                && rest.trim_start().starts_with('=')
            {
                panic!(
                    "{}:{}: install snippets must use `cargo add statengine`; found `{trimmed}`",
                    path.display(),
                    index + 1
                );
            }

            if let Some(rest) = trimmed.strip_prefix("cargo add statengine") {
                cargo_add += 1;
                assert!(
                    !rest.contains('@') && !rest.contains("--version"),
                    "{}:{}: `cargo add statengine` must not pin a version; found `{trimmed}`",
                    path.display(),
                    index + 1
                );
            }
        }
    }

    assert!(cargo_add > 0, "no `cargo add statengine` snippets found");
}
