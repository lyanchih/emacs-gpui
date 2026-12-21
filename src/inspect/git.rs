//! Git's NUL-separated raw directory provides exact paths, even for quoted patch headers.
use super::{
    Event, Inspector,
    browser::{self, Entry, Sheet},
};
use crate::apps::stream::{quoted, ssh_command};
use anyhow::{Context as _, Result, ensure};
use gpui::Context;
use std::process::Command;

pub(super) fn run(path: &str, host: Option<&str>, args: &[&str]) -> Result<String> {
    let base = [
        "--no-pager",
        "--literal-pathspecs",
        "-C",
        path,
        "-c",
        "color.ui=false",
        "-c",
        "diff.submodule=short",
    ];
    let cmd = if let Some(host) = host {
        let argv = base
            .iter()
            .chain(args)
            .map(|s| quoted(s))
            .collect::<Vec<_>>()
            .join(" ");
        ssh_command(
            host,
            &format!("export GIT_OPTIONAL_LOCKS=0; exec git {argv}"),
        )?
    } else {
        let mut cmd = Command::new("git");
        cmd.env("GIT_OPTIONAL_LOCKS", "0").args(base).args(args);
        cmd
    };
    browser::output(cmd)
}

pub struct File {
    pub(super) path: String,
    old: String,
    new: String,
}

pub(super) struct ReturnPoint {
    tab: usize,
    selected: usize,
    filter: String,
    top: usize,
}

fn add(sheet: &mut Sheet, depth: usize, old: String, new: String, text: String) {
    let mut entry = Entry::new(vec![old, new, text], String::new());
    entry.depth = depth;
    entry.branch = depth < 3;
    if depth > 0
        && let Some(prev) = sheet.entries.last_mut()
        && prev.depth >= depth
    {
        prev.branch = false;
    }
    sheet.entries.push(entry);
}

fn start(range: &str) -> Result<usize> {
    Ok(range
        .get(1..)
        .context("Missing line range")?
        .split(',')
        .next()
        .unwrap()
        .parse()?)
}

fn section(sheet: &mut Sheet, title: &str, data: &str) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    let (raw, patch) = data.split_once("\0\0").context("Invalid Git raw patch")?;
    let mut records = raw.split('\0');
    let mut patches = patch.split("\ndiff --git ");
    add(sheet, 0, String::new(), String::new(), title.into());
    while let Some(header) = records.next() {
        let path = records.next().context("Missing Git path")?;
        let fields = header.split_whitespace().collect::<Vec<_>>();
        ensure!(fields.len() == 5, "Invalid Git status");
        let status = fields[4];
        ensure!(
            status != "U",
            "Unmerged path · select a resolved file in TAB status"
        );
        let patch = patches.next().context("Missing file patch")?;
        let index = sheet.entries.len();
        sheet.files.insert(
            index,
            File {
                path: path.into(),
                old: fields[2].into(),
                new: fields[3].into(),
            },
        );
        add(
            sheet,
            1,
            String::new(),
            String::new(),
            format!("{status}   {path}"),
        );
        let mut coords = None;
        for line in patch.lines().skip(1) {
            if let Some(rest) = line.strip_prefix("@@ ") {
                let mut ranges = rest.split_whitespace();
                let old = start(ranges.next().context("Missing old range")?)?;
                let new = start(ranges.next().context("Missing new range")?)?;
                coords = Some((old, new));
                add(sheet, 2, String::new(), String::new(), line.into());
            } else if let Some((old, new)) = coords.as_mut() {
                let (a, b) = match line.as_bytes().first() {
                    Some(b'+') => (false, true),
                    Some(b'-') => (true, false),
                    Some(b' ') => (true, true),
                    _ => continue,
                };
                let left = if a { old.to_string() } else { String::new() };
                let right = if b { new.to_string() } else { String::new() };
                *old += usize::from(a);
                *new += usize::from(b);
                add(sheet, 3, left, right, line.into());
            } else if line.starts_with("Binary files")
                || line.starts_with("old mode")
                || line.starts_with("new mode")
            {
                sheet.entries[index].cells[2].push_str(if line.starts_with("Binary") {
                    "   [binary]"
                } else {
                    line
                });
            }
        }
        if let Some(last) = sheet.entries.last_mut() {
            last.branch = false;
        }
    }
    ensure!(patches.next().is_none(), "Ambiguous Git patch layout");
    Ok(())
}

fn diff(
    path: &str,
    host: Option<&str>,
    revision: Option<&str>,
    file: Option<&str>,
) -> Result<Sheet> {
    let title = revision
        .map(|s| format!("Commit  {}", &s[..s.len().min(12)]))
        .unwrap_or_else(|| "Working tree".into());
    let mut sheet = Sheet::new(
        format!("Git   ·   {title}"),
        "1–4 section   M-1…4 peers   n/p ↓↑   ← → fold   TAB toggle   RET visit   b back",
        &[("Old", 0.09), ("New", 0.09), ("Patch", 0.82)],
    );
    let mut read = |name: &str, initial: Vec<&'static str>| -> Result<()> {
        let mut args = initial;
        args.extend([
            "--raw",
            "--no-abbrev",
            "-z",
            "--patch",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--unified=3",
            "--ignore-submodules=all",
        ]);
        if let Some(id) = revision {
            args.push(id);
        }
        args.push("--");
        if let Some(file) = file {
            args.push(file);
        }
        section(&mut sheet, name, &run(path, host, &args)?)
    };
    if let Some(id) = revision {
        ensure!(
            matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid commit"
        );
        read(
            &title,
            vec!["show", "--format=", "--diff-merges=first-parent"],
        )?;
    } else {
        read("Unstaged", vec!["diff"])?;
        read("Staged", vec!["diff", "--cached"])?;
    }
    if sheet.entries.is_empty() {
        sheet.title.push_str("   ·   No tracked changes");
    }
    Ok(sheet)
}

fn parent(sheet: &Sheet, i: usize) -> usize {
    let depth = sheet.entries[i].depth;
    sheet.entries[..i]
        .iter()
        .rposition(|r| r.depth < depth)
        .unwrap_or(i)
}

// The flat patch is in preorder. A section ends at its next peer or ancestor.
fn level(sheet: &mut Sheet, level: usize, i: usize, peers: bool) -> usize {
    if i >= sheet.entries.len() {
        return i;
    }
    let mut root = i;
    // Code lines belong to hunks. Shallower requests target the enclosing section.
    while sheet.entries[root].depth >= level.min(3) {
        root = parent(sheet, root);
    }
    let depth = sheet.entries[root].depth;
    let start = if peers { 0 } else { root };
    for (offset, entry) in sheet.entries[start..].iter_mut().enumerate() {
        if !peers && offset > 0 && entry.depth <= depth {
            break;
        }
        if entry.branch && entry.depth >= depth && entry.depth < level {
            entry.collapsed = entry.depth + 1 == level;
        }
    }
    // Search may select a row under a folded parent. Reveal just its path.
    let mut ancestor = root;
    while sheet.entries[ancestor].depth > 0 {
        ancestor = parent(sheet, ancestor);
        sheet.entries[ancestor].collapsed = false;
    }
    if sheet.entries[i].depth >= level {
        root
    } else {
        i
    }
}

fn visit(sheet: &Sheet, i: usize) {
    let Some((&index, file)) = sheet.files.range(..=i).next_back() else {
        return;
    };
    let e = &sheet.entries[i];
    let row = if e.depth == 3 {
        Some(e)
    } else {
        let mut lines = sheet.entries[i + 1..]
            .iter()
            .take_while(|r| r.depth > e.depth);
        let first = lines.find(|r| r.depth == 3 && r.cells[2].starts_with(['+', '-']));
        // In a replacement block the removed lines precede the new lines.
        if first.is_some_and(|r| r.cells[2].starts_with('-')) {
            lines
                .take_while(|r| r.depth == 3 && r.cells[2].starts_with(['+', '-']))
                .find(|r| r.cells[2].starts_with('+'))
                .or(first)
        } else {
            first
        }
    };
    let (old, line) = row
        .map(|r| {
            let old = r.cells[1].is_empty();
            (
                old,
                r.cells[usize::from(!old)].parse::<usize>().unwrap_or(1),
            )
        })
        .unwrap_or_else(|| (sheet.entries[index].cells[2].starts_with('D'), 1));
    let blob = if old { &file.old } else { &file.new };
    let expected = row.and_then(|r| r.cells[2].get(1..));
    Event::send("visit",&serde_json::json!({"path":file.path,"line":line,"blob":blob,"old":old,"expected":expected}).to_string());
}

impl Inspector {
    fn show_diff(
        &mut self,
        rev: Option<String>,
        file: Option<String>,
        depth: usize,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let request = self.generation;
        let opts = self.options.clone();
        self.status = "Reading Git diff…".into();
        cx.spawn(async move |this, cx| {
            let result = blocking::unblock(move || {
                diff(
                    &opts.path,
                    opts.hosts.first().map(String::as_str),
                    rev.as_deref(),
                    file.as_deref(),
                )
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                if request != view.generation {
                    return;
                }
                match result {
                    Ok(mut sheet) => {
                        level(&mut sheet, depth, 0, true);
                        view.git_return = Some(ReturnPoint {
                            tab: view.tab,
                            selected: view.selected,
                            top: view.top,
                            filter: std::mem::take(&mut view.filter),
                        });
                        view.sheets.push(sheet);
                        view.tab = view.sheets.len() - 1;
                        view.reindex(true);
                        view.status.clear();
                        Event::loaded();
                    }
                    Err(err) => {
                        view.status = err.to_string();
                        Event::error(&view.status);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn git_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let peers = key.strip_prefix("M-");
        let depth = peers
            .unwrap_or(key)
            .parse::<usize>()
            .ok()
            .filter(|v| (1..=4).contains(v));
        let current = self.visible.get(self.selected).copied();
        if key == "back" {
            self.generation += 1;
            self.status.clear();
            if let Some(saved) = self.git_return.take() {
                self.sheets.pop();
                self.tab = saved.tab;
                self.selected = saved.selected;
                self.top = saved.top;
                self.filter = saved.filter;
                self.reindex(false);
            }
            return true;
        }
        if self.git_return.is_none() {
            if key == "diff" {
                self.show_diff(None, None, 2, cx);
                return true;
            }
            if key == "tab" {
                self.generation += 1;
                self.filter.clear();
                self.status.clear();
                return false;
            }
            let Some(i) = current else {
                return false;
            };
            let row = &self.sheets[self.tab].entries[i];
            if key == "emacs_diff" && self.tab == 0 {
                Event::send("commit", &row.value);
                return true;
            }
            if depth.is_some() || matches!(key, "open" | "right" | "forward") {
                let value = row.value.clone();
                if self.tab == 0 {
                    self.show_diff(Some(value), None, depth.unwrap_or(3), cx);
                } else if row.cells[0] == "??" {
                    Event::send(
                        "visit",
                        &serde_json::json!({"path":value,"line":1}).to_string(),
                    );
                } else {
                    self.show_diff(None, Some(value), depth.unwrap_or(4), cx);
                }
                return true;
            }
            return false;
        }
        let sheet = &mut self.sheets[self.tab];
        let mut i = current.unwrap_or(0);
        if let Some(depth) = depth {
            if current.is_none() {
                return true;
            }
            i = level(sheet, depth, i, peers.is_some());
        } else {
            if current.is_none() {
                return key == "tab";
            }
            let entry = &mut sheet.entries[i];
            match key {
                "open" if entry.depth > 0 => {
                    visit(sheet, i);
                    return true;
                }
                "copy" if entry.depth > 0 => {
                    if let Some((_, file)) = sheet.files.range(..=i).next_back() {
                        Event::send("copy", &file.path);
                    }
                    return true;
                }
                "left" if entry.branch && !entry.collapsed => entry.collapsed = true,
                "left" => i = parent(sheet, i),
                "right" if entry.branch && entry.collapsed => entry.collapsed = false,
                "right" if entry.branch => i += 1,
                "tab" | "open" if entry.branch => entry.collapsed = !entry.collapsed,
                "tab" => return true,
                _ => return false,
            }
        }
        self.filter.clear();
        self.reindex(false);
        self.selected = self.visible.partition_point(|&v| v < i);
        self.clamp_selection();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{diff, level, parent, run};
    use std::fs;

    #[test]
    fn local_and_peer_levels_preserve_unrelated_folds() {
        use super::{Sheet, add};
        let mut s = Sheet::new(String::new(), "", &[]);
        // Two hunks in file A, one in file B, another in staged file C.
        for d in [0, 1, 2, 3, 2, 3, 1, 2, 3, 0, 1, 2, 3] {
            add(&mut s, d, String::new(), String::new(), String::new());
        }
        assert_eq!(level(&mut s, 3, 3, false), 2);
        assert_eq!(s.visible(""), [0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        level(&mut s, 2, 6, false);
        level(&mut s, 3, 4, true);
        assert_eq!(s.visible(""), [0, 1, 2, 4, 6, 9, 10, 11]);
        level(&mut s, 4, 4, false);
        assert_eq!(s.visible(""), [0, 1, 2, 4, 5, 6, 9, 10, 11]);
        assert_eq!(level(&mut s, 4, 5, true), 5);
        assert_eq!(s.visible(""), [0, 1, 2, 3, 4, 5, 6, 9, 10, 11, 12]);
        assert_eq!(level(&mut s, 2, 3, false), 1);
        assert_eq!(s.visible(""), [0, 1, 6, 9, 10, 11, 12]);
        level(&mut s, 1, 1, false);
        level(&mut s, 2, 10, true);
        assert_eq!(s.visible(""), [0, 9, 10]);
        level(&mut s, 4, 9, true);
        assert_eq!(s.visible("").len(), 13);
    }

    #[test]
    fn staged_unstaged_and_history() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap();
        let git = |args: &[&str]| run(dir, None, args).unwrap();
        let name = "x ' 中文 [1].rs";
        let path = tmp.path().join(name);
        git(&["init", "-q"]);
        let base = (1..=24).map(|n| format!("line {n}\n")).collect::<String>();
        fs::write(&path, &base).unwrap();
        git(&["add", "--", name]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=t@example.org",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "first",
        ]);
        let sha = git(&["rev-parse", "HEAD"]);
        let history = diff(dir, None, Some(sha.trim()), None).unwrap();
        assert_eq!(
            history.entries.last().unwrap().cells,
            ["", "24", "+line 24"]
        );
        let staged = base.replace("line 3\n", "staged\n");
        fs::write(&path, &staged).unwrap();
        git(&["add", "--", name]);
        fs::write(
            &path,
            staged
                .replace("line 1\n", "plus\nline 1\n")
                .replace("line 20\n", ""),
        )
        .unwrap();
        let mut s = diff(dir, None, None, Some(name)).unwrap();
        assert_eq!(s.files.len(), 2);
        assert!(s.files.values().all(|f| f.path == name));
        let i = s
            .entries
            .iter()
            .position(|r| r.cells[2] == "-line 20")
            .unwrap();
        assert_eq!(s.entries[i].cells[0], "20");
        assert_eq!(s.entries[i + 1].cells, ["21", "21", " line 21"]);
        assert_eq!(s.entries[parent(&s, i)].depth, 2);
        for (depth, count) in [(1, 2), (2, 4), (3, 7)] {
            level(&mut s, depth, 0, true);
            let sel = level(&mut s, depth, i, false);
            assert_eq!(s.entries[sel].depth, depth - 1);
            assert_eq!(s.visible("").len(), count);
        }
        level(&mut s, 4, 0, true);
        assert_eq!(s.entries.len(), s.visible("").len());
        fs::remove_file(&path).unwrap();
        let deleted = diff(dir, None, None, None).unwrap();
        assert!(deleted.entries[1].cells[2].starts_with("D "));
        assert!(deleted.entries.iter().any(|r| r.cells[2] == "-staged"));
    }
}
