//! File and CLI adapters. All parsing and external commands run off the UI thread.
use super::{Kind, Options};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    fs,
    process::{Command, Stdio},
};

pub struct Entry {
    pub cells: Vec<String>,
    pub value: String,
    pub depth: usize,
    pub branch: bool,
    pub collapsed: bool,
}
impl Entry {
    pub fn new(cells: Vec<String>, value: String) -> Self {
        Self {
            cells,
            value,
            depth: 0,
            branch: false,
            collapsed: false,
        }
    }
}
pub struct Sheet {
    pub title: String,
    pub keys: &'static str,
    pub columns: &'static [(&'static str, f32)],
    pub entries: Vec<Entry>,
    pub files: std::collections::BTreeMap<usize, super::git::File>,
}
impl Sheet {
    pub fn new(title: String, keys: &'static str, columns: &'static [(&'static str, f32)]) -> Self {
        Self {
            title,
            keys,
            columns,
            entries: Vec::new(),
            files: Default::default(),
        }
    }
    pub fn visible(&self, query: &str) -> Vec<usize> {
        let mut hidden = usize::MAX;
        let query = query.to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                if !query.is_empty() {
                    return (r.cells.iter().any(|s| s.to_lowercase().contains(&query))
                        || r.value.to_lowercase().contains(&query))
                    .then_some(i);
                }
                if r.depth > hidden {
                    return None;
                }
                hidden = if r.collapsed { r.depth } else { usize::MAX };
                Some(i)
            })
            .collect()
    }
}

fn json_tree(text: &str) -> Result<Sheet> {
    fn visit(
        sheet: &mut Sheet,
        v: &Value,
        key: &str,
        path: String,
        depth: usize,
        remaining: &mut usize,
    ) -> Result<()> {
        *remaining = remaining
            .checked_sub(path.len())
            .context("JSON pointers exceed 64 MiB")?;
        ensure!(sheet.entries.len() < 500_000, "JSON exceeds 500,000 nodes");
        let (category, summary, branch) = match v {
            Value::Object(o) => ("object", format!("{{ {} }}", o.len()), !o.is_empty()),
            Value::Array(a) => ("array", format!("[ {} ]", a.len()), !a.is_empty()),
            Value::String(s) => ("string", s.clone(), false),
            Value::Number(n) => ("number", n.to_string(), false),
            Value::Bool(b) => ("bool", b.to_string(), false),
            Value::Null => ("null", "null".into(), false),
        };
        sheet.entries.push(Entry {
            cells: vec![key.into(), category.into(), summary],
            value: path.clone(),
            depth,
            branch,
            collapsed: branch && depth >= 2,
        });
        if let Some(obj) = v.as_object() {
            for (k, child) in obj {
                visit(
                    sheet,
                    child,
                    k,
                    format!("{path}/{}", k.replace('~', "~0").replace('/', "~1")),
                    depth + 1,
                    remaining,
                )?;
            }
        } else if let Some(array) = v.as_array() {
            for (i, child) in array.iter().enumerate() {
                visit(
                    sheet,
                    child,
                    &format!("[{i}]"),
                    format!("{path}/{i}"),
                    depth + 1,
                    remaining,
                )?;
            }
        }
        Ok(())
    }
    let value: Value = serde_json::from_str(text)?;
    let mut sheet = Sheet::new(
        "JSON tree".into(),
        "RET expand   ← → fold / unfold   c pointer   v value",
        &[("Key", 0.42), ("Type", 0.13), ("Value", 0.45)],
    );
    visit(&mut sheet, &value, "$", String::new(), 0, &mut (64 << 20))?;
    sheet.title = format!("JSON   ·   {} nodes", sheet.entries.len());
    Ok(sheet)
}

pub(super) fn output(mut cmd: Command) -> Result<String> {
    let result = cmd.stdin(Stdio::null()).output()?;
    if !result.status.success() {
        bail!(
            "{}",
            String::from_utf8_lossy(&result.stderr)
                .lines()
                .last()
                .unwrap_or("Command failed")
        );
    }
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}

fn git(path: &str, host: Option<&str>) -> Result<Vec<Sheet>> {
    let run = |args: &[&str]| super::git::run(path, host, args);
    let status = run(&[
        "status",
        "--porcelain=v1",
        "-z",
        "--branch",
        "--no-renames",
        "--untracked-files=all",
    ])?;
    let mut records = status.split_terminator('\0');
    let branch = records.next().unwrap_or("HEAD").trim_start_matches("## ");
    let mut files = Sheet::new(
        format!("Git   ·   {branch}   ·   working tree"),
        "f / RET file diff   d all changes   TAB history   c path",
        &[("Index / tree", 0.18), ("File", 0.82)],
    );
    for line in records {
        if let Some(filename) = line.get(3..) {
            files.entries.push(Entry::new(
                vec![line[..2].into(), filename.into()],
                filename.into(),
            ));
        }
    }
    let mut commits = Sheet::new(
        format!("Git   ·   {branch}   ·   {} changed", files.entries.len()),
        "f / RET diff   d working tree   TAB status   D Emacs diff   c SHA",
        &[
            ("Commit", 0.14),
            ("Date", 0.14),
            ("Author", 0.17),
            ("Graph / subject", 0.55),
        ],
    );
    let log = run(&[
        "log",
        "--all",
        "--graph",
        "--max-count=10000",
        "--decorate=short",
        "--pretty=format:%x1f%H%x1f%as%x1f%an%x1f%d%x1f%s",
    ])?;
    for line in log.lines() {
        let fields = line.splitn(6, '\x1f').collect::<Vec<_>>();
        if let [graph, hash, date, author, refs, subject] = fields[..]
            && hash.len() >= 8
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            commits.entries.push(Entry::new(
                vec![
                    hash[..8].into(),
                    date.into(),
                    author.into(),
                    format!("{graph}{refs} {subject}"),
                ],
                hash.into(),
            ));
        }
    }
    Ok(vec![commits, files])
}
pub fn load(opts: &Options, text: &str) -> Result<Vec<Sheet>> {
    let path = &opts.path;
    Ok(match opts.kind {
        Kind::Git => git(path, opts.hosts.first().map(String::as_str))?,
        Kind::Json => {
            if path.is_empty() {
                vec![json_tree(text)?]
            } else {
                vec![json_tree(&fs::read_to_string(path)?)?]
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pointers_filters_and_folding() {
        let mut sheet = json_tree(r#"{"a/b":{"~key":[false,"針 Needle"]},"b":1}"#).unwrap();
        let found = sheet.visible("needle");
        assert_eq!(found.len(), 1);
        let leaf = found[0];
        assert_eq!(sheet.entries[leaf].value, "/a~1b/~0key/1");
        assert!(!sheet.visible("").contains(&leaf));
        sheet.entries[2].collapsed = false;
        assert!(sheet.visible("").contains(&leaf));
        sheet.entries[0].collapsed = true;
        assert_eq!(sheet.visible(""), vec![0]);
        assert!(json_tree("{oops").is_err());
    }

    #[test]
    fn git_history_and_untracked_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        for args in [
            vec!["init", "-q"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=t@example.org",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "Test subject",
            ],
        ] {
            let mut cmd = Command::new("git");
            cmd.args(["-C", path]).args(args);
            output(cmd).unwrap();
        }
        fs::write(dir.path().join("working tree"), "hello").unwrap();
        let s = git(path, None).unwrap();
        assert!(s[0].entries[0].cells[3].contains("Test subject"));
        assert!(s[1].entries[0].value.contains("working tree"));
    }
}
