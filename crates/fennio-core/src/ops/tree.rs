use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Mutex, atomic::AtomicUsize},
};

use ignore::WalkState;

use super::find::{each_entry, entry_kind, lock, search_root, walker};
use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{EntryKind, TreeNode, TreeRequest, TreeResponse},
    limits,
};

const DEFAULT_DEPTH: usize = 3;
/// Rough length of a line such as `… 12 more`.
const OMITTED_BYTES: usize = 16;

pub fn tree(ctx: &Context, request: &TreeRequest) -> Result<TreeResponse> {
    let root = search_root(ctx, request.path.as_deref())?;
    if !root.is_dir() {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!("{} is not a folder", ctx.show(&root).display()),
        )
        .hint("Use `info` to describe a file, or `view` to read it."));
    }
    let depth = request.depth.unwrap_or(DEFAULT_DEPTH).max(1);
    let most = request
        .entries
        .unwrap_or(limits::DEFAULT_TREE_ENTRIES)
        .max(1);

    let mut builder = walker(ctx, &root, request.hidden, request.no_ignore);
    // One level more, to say how much is in the folders at the end.
    builder.max_depth(Some(depth.saturating_add(1)));
    let folders: Mutex<HashMap<PathBuf, Vec<(EntryKind, String)>>> = Mutex::default();
    each_entry(&builder, &AtomicUsize::new(0), |entry| {
        if let Some(parent) = entry.path().parent() {
            let name = entry.file_name().to_string_lossy().into_owned();
            lock(&folders)
                .entry(parent.to_owned())
                .or_default()
                .push((entry_kind(entry), name));
        }
        WalkState::Continue
    });
    let folders = folders.into_inner().unwrap_or_else(|e| e.into_inner());

    let mut plan = Plan::new(folders, most);
    plan.fill(&root, depth);
    let name = ctx.show(&root).display().to_string();
    let (mut files, mut dirs) = (0, 0);
    let root = plan.node(&root, name, EntryKind::Dir, &mut files, &mut dirs);
    Ok(TreeResponse { root, files, dirs })
}

/// Decides how many entries of each folder to show. Upper levels go first, so
/// that a big tree loses its depths and not its later folders.
struct Plan {
    folders: HashMap<PathBuf, Vec<(EntryKind, String)>>,
    shown: HashMap<PathBuf, usize>,
    most: usize,
}

impl Plan {
    fn new(mut folders: HashMap<PathBuf, Vec<(EntryKind, String)>>, most: usize) -> Self {
        for entries in folders.values_mut() {
            // Folders first.
            entries.sort_unstable_by(|a, b| {
                let file = |kind| kind != EntryKind::Dir;
                (file(a.0), &a.1).cmp(&(file(b.0), &b.1))
            });
        }
        Self {
            folders,
            shown: HashMap::new(),
            most,
        }
    }

    fn fill(&mut self, root: &Path, depth: usize) {
        let mut left = limits::MAX_OUTPUT_BYTES;
        let mut queue = VecDeque::from([(root.to_owned(), 1)]);
        while let Some((folder, level)) = queue.pop_front() {
            let Some(entries) = self.folders.get(&folder) else {
                continue;
            };
            let mut count = 0;
            for (kind, name) in entries.iter().take(self.most) {
                let size = 2 * level + name.len() + 2 + OMITTED_BYTES;
                if size > left {
                    break;
                }
                left -= size;
                count += 1;
                if *kind == EntryKind::Dir && level < depth {
                    queue.push_back((folder.join(name), level + 1));
                }
            }
            self.shown.insert(folder, count);
        }
    }

    fn node(
        &self,
        path: &Path,
        name: String,
        kind: EntryKind,
        files: &mut usize,
        dirs: &mut usize,
    ) -> TreeNode {
        let entries = self.folders.get(path).map_or(&[][..], Vec::as_slice);
        let shown = self.shown.get(path).copied().unwrap_or(0);
        let children = entries[..shown]
            .iter()
            .map(|(kind, name)| {
                if *kind == EntryKind::Dir {
                    *dirs += 1;
                } else {
                    *files += 1;
                }
                self.node(&path.join(name), name.clone(), *kind, files, dirs)
            })
            .collect();
        TreeNode {
            name,
            kind,
            children,
            omitted: entries.len() - shown,
        }
    }
}

fn render_node(node: &TreeNode, level: usize, out: &mut String) {
    let indent = "  ".repeat(level);
    out.push_str(&indent);
    out.push_str(&node.name);
    if node.kind == EntryKind::Dir && !node.name.ends_with('/') {
        out.push('/');
    }
    if node.children.is_empty() {
        if node.omitted > 0 {
            out.push_str(&format!(" ({} inside)", node.omitted));
        }
        out.push('\n');
        return;
    }
    out.push('\n');
    for child in &node.children {
        render_node(child, level + 1, out);
    }
    if node.omitted > 0 {
        out.push_str(&format!("{indent}  … {} more\n", node.omitted));
    }
}

impl Render for TreeResponse {
    fn render(&self) -> String {
        let mut out = String::new();
        render_node(&self.root, 0, &mut out);
        let word = |count, one: &str, many: &str| {
            format!("{count} {}", if count == 1 { one } else { many })
        };
        out.push_str(&format!(
            "{}, {}\n",
            word(self.dirs, "folder", "folders"),
            word(self.files, "file", "files")
        ));
        out
    }
}
