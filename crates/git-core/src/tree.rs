use std::collections::{BTreeMap, HashSet};

use crate::types::{ChangedFile, CheckState, FileTreeNode};

#[derive(Default)]
struct DirBuilder {
    dirs: BTreeMap<String, DirBuilder>,
    files: Vec<(String, ChangedFile)>,
}

impl DirBuilder {
    fn insert(&mut self, parts: &[&str], file: ChangedFile) {
        if parts.len() <= 1 {
            let name = parts.first().copied().unwrap_or(&file.path).to_string();
            self.files.push((name, file));
        } else {
            self.dirs
                .entry(parts[0].to_string())
                .or_default()
                .insert(&parts[1..], file);
        }
    }

    fn into_nodes(self, prefix: &str, compact_middle: bool) -> Vec<FileTreeNode> {
        let mut nodes = Vec::new();

        for (dir_name, mut sub) in self.dirs {
            let mut label = dir_name.clone();
            let mut full_path = if prefix.is_empty() {
                dir_name
            } else {
                format!("{prefix}/{dir_name}")
            };

            // JetBrains-style compact middle packages: fold single-child empty directories into one row
            if compact_middle {
                while sub.files.is_empty() && sub.dirs.len() == 1 {
                    let (child_name, child_builder) = sub.dirs.into_iter().next().unwrap();
                    label.push('/');
                    label.push_str(&child_name);
                    full_path.push('/');
                    full_path.push_str(&child_name);
                    sub = child_builder;
                }
            }

            let children = sub.into_nodes(&full_path, compact_middle);
            let file_count = count_files(&children);
            nodes.push(FileTreeNode::Directory {
                name: label,
                full_path,
                children,
                file_count,
            });
        }

        let mut files = self.files;
        files.sort_by_key(|a| a.0.to_lowercase());
        for (name, file) in files {
            nodes.push(FileTreeNode::File { name, file });
        }

        nodes
    }
}

fn count_files(nodes: &[FileTreeNode]) -> usize {
    nodes
        .iter()
        .map(|n| match n {
            FileTreeNode::Directory { file_count, .. } => *file_count,
            FileTreeNode::File { .. } => 1,
        })
        .sum()
}

/// Build a JetBrains-style directory tree from a flat list of changed files.
pub fn build_file_tree(files: &[ChangedFile], compact_middle: bool) -> Vec<FileTreeNode> {
    let mut root = DirBuilder::default();
    for file in files {
        let parts: Vec<&str> = file.path.split('/').filter(|s| !s.is_empty()).collect();
        root.insert(&parts, file.clone());
    }
    root.into_nodes("", compact_middle)
}

/// Collect all file paths nested inside a tree node.
pub fn collect_node_paths(node: &FileTreeNode, out: &mut Vec<String>) {
    match node {
        FileTreeNode::File { file, .. } => out.push(file.path.clone()),
        FileTreeNode::Directory { children, .. } => {
            for child in children {
                collect_node_paths(child, out);
            }
        }
    }
}

/// Collect all directory keys in a tree (for Expand All / Collapse All).
pub fn collect_dir_keys(nodes: &[FileTreeNode], out: &mut Vec<String>) {
    for node in nodes {
        if let FileTreeNode::Directory {
            full_path,
            children,
            ..
        } = node
        {
            out.push(full_path.clone());
            collect_dir_keys(children, out);
        }
    }
}

/// Compute tri-state checkbox state for a directory or group.
pub fn compute_group_check_state(
    paths: &[String],
    checked_files: &HashSet<String>,
    partially_checked_files: &HashSet<String>,
) -> CheckState {
    if paths.is_empty() {
        return CheckState::Unchecked;
    }
    let mut all_checked = true;
    let mut any_checked = false;

    for path in paths {
        if partially_checked_files.contains(path) {
            return CheckState::Indeterminate;
        }
        if checked_files.contains(path) {
            any_checked = true;
        } else {
            all_checked = false;
        }
    }

    if all_checked {
        CheckState::Checked
    } else if any_checked {
        CheckState::Indeterminate
    } else {
        CheckState::Unchecked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::FileStatus;

    #[test]
    fn test_compact_middle_directories() {
        let files = vec![
            ChangedFile {
                path: "app/src/main/java/com/demo/MainActivity.kt".into(),
                old_path: None,
                status: FileStatus::Modified,
            },
            ChangedFile {
                path: "app/src/main/java/com/demo/DiffView.kt".into(),
                old_path: None,
                status: FileStatus::Added,
            },
        ];

        let tree = build_file_tree(&files, true);
        assert_eq!(tree.len(), 1);
        match &tree[0] {
            FileTreeNode::Directory {
                name,
                file_count,
                children,
                ..
            } => {
                assert_eq!(name, "app/src/main/java/com/demo");
                assert_eq!(*file_count, 2);
                assert_eq!(children.len(), 2);
            }
            _ => panic!("expected compacted directory"),
        }
    }
}
