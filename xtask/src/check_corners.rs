//! Corner policy: controls use a named tier, and nested boxes derive their corner from the inset.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct Finding {
    path: PathBuf,
    line: usize,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}: use a named corner or nested_radius",
            self.path.display(),
            self.line
        )
    }
}

pub fn check(workspace: &Path) -> io::Result<Vec<Finding>> {
    let mut files = Vec::new();
    collect(&workspace.join("crates/lobby-desktop/src"), &mut files)?;
    files.sort();
    let mut found = Vec::new();
    for path in files {
        let relative = path.strip_prefix(workspace).unwrap_or(&path);
        found.extend(
            check_text(&fs::read_to_string(&path)?)
                .into_iter()
                .map(|line| Finding {
                    path: relative.to_owned(),
                    line,
                }),
        );
    }
    Ok(found)
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

/// The 1-based lines with sized helpers or direct numeric corners, above `#[cfg(test)]`.
fn check_text(text: &str) -> Vec<usize> {
    let code = text
        .lines()
        .take_while(|line| !line.trim_start().starts_with("#[cfg(test)]"))
        .map(|line| line.split("//").next().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    let mut lines = Vec::new();
    for (at, _) in code.match_indices(".rounded") {
        let rest = &code[at + ".rounded".len()..];
        let Some((suffix, arg)) = rest.split_once('(') else {
            continue;
        };
        let suffix = suffix.trim_end();
        if !suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            continue;
        }
        let sized = ["sm", "md", "lg", "xl", "2xl", "3xl"]
            .contains(&suffix.rsplit('_').next().unwrap_or_default());
        let mut arg = arg.trim_start();
        if let Some((unit, inner)) = arg.split_once('(')
            && matches!(unit.trim().rsplit("::").next(), Some("u" | "px"))
        {
            arg = inner.trim_start();
        }
        let numeric = arg.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+');
        if sized || numeric {
            lines.push(code[..at].bytes().filter(|b| *b == b'\n').count() + 1);
        }
    }
    lines.sort_unstable();
    lines.dedup();
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_use_tiers_in_every_direction() {
        for side in ["", "t_", "b_", "l_", "r_", "tl_", "tr_", "bl_", "br_"] {
            for size in ["sm", "md", "lg", "xl", "2xl", "3xl"] {
                assert_eq!(check_text(&format!("x.rounded_{side}{size}()")), vec![1]);
            }
        }
        for side in ["", "_t", "_b", "_l", "_r", "_tl", "_tr", "_bl", "_br"] {
            for value in ["8.", "u(8.)", "px(8.)", "gpui_kit::px(8.)", "u(\n 8.)"] {
                assert_eq!(check_text(&format!("x.rounded{side}( {value})")), vec![1]);
            }
        }
    }

    #[test]
    fn derived_constants_circles_and_tests_are_left_alone() {
        assert!(
            check_text(
                "const ROW_RADIUS: f32 = 2. * PAD;\nx.rounded(u(ROW_RADIUS))\n\
            x.rounded_tl(nested_radius(CONTROL_RADIUS, PAD))\nx.rounded_full()\n\
            x.rounded_none() // x.rounded_md()\n#[cfg(test)]\nx.rounded_sm()\n"
            )
            .is_empty()
        );
    }
}
