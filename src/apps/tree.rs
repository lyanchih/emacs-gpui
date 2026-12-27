//! Typed nodes shared by file documents and incoming MQTT messages.
use super::{ACCENT, CAP, MUTED, PANEL, Tool, cell, row};
use anyhow::{Result, ensure};
use ciborium::Value;
use gpui::*;
use std::{collections::VecDeque, path::Path};

const MAX_NODES: usize = 500_000;

pub(crate) struct Node {
    key: String,
    kind: &'static str,
    summary: String,
    depth: usize,
    branch: bool,
    folded: bool,
}

impl Node {
    fn matches(&self, filter: &str) -> bool {
        filter.is_empty()
            || [&self.key, self.kind, &self.summary]
                .iter()
                .any(|s| s.to_lowercase().contains(filter))
    }
}

fn bytes(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::from("0x");
    for byte in data {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn flatten(nodes: &mut Vec<Node>, key: String, value: Value, depth: usize) -> Result<()> {
    ensure!(
        nodes.len() < MAX_NODES && depth <= 256,
        "Document exceeds tree limits"
    );
    let (kind, summary, branch) = match &value {
        Value::Map(items) => (
            "object",
            format!("{{ {} }}", items.len()),
            !items.is_empty(),
        ),
        Value::Array(items) => ("array", format!("[ {} ]", items.len()), !items.is_empty()),
        Value::Text(s) => ("string", s.clone(), false),
        Value::Integer(n) => ("integer", i128::from(*n).to_string(), false),
        Value::Float(n) => ("float", n.to_string(), false),
        Value::Bool(b) => ("bool", b.to_string(), false),
        Value::Null => ("null", "null".into(), false),
        Value::Bytes(b) => ("bytes", bytes(b), false),
        Value::Tag(n, _) => ("tag", n.to_string(), true),
        _ => anyhow::bail!("Unknown document value"),
    };
    nodes.push(Node {
        key,
        kind,
        summary,
        branch,
        depth,
        folded: branch && depth >= 2,
    });
    match value {
        Value::Map(items) => {
            for (key, v) in items {
                let label = match key {
                    Value::Text(k) => k,
                    Value::Integer(n) => i128::from(n).to_string(),
                    Value::Bytes(b) => bytes(&b),
                    k => format!("{k:?}"),
                };
                flatten(nodes, label, v, depth + 1)?;
            }
        }
        Value::Array(items) => {
            for (i, v) in items.into_iter().enumerate() {
                flatten(nodes, format!("[{i}]"), v, depth + 1)?;
            }
        }
        Value::Tag(_, v) => flatten(nodes, "value".into(), *v, depth + 1)?,
        _ => (),
    }
    Ok(())
}

fn decode_cbor(mut data: &[u8]) -> Result<Value> {
    let value = ciborium::from_reader(&mut data)?;
    ensure!(data.is_empty(), "Expected a single CBOR value");
    Ok(value)
}

pub(super) fn read(path: &Path) -> Result<Vec<Node>> {
    let data = std::fs::read(path)?;
    let value = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cbor"))
    {
        decode_cbor(&data)?
    } else {
        serde_json::from_slice(&data)?
    };
    let mut nodes = Vec::new();
    flatten(&mut nodes, "$".into(), value, 0)?;
    Ok(nodes)
}

pub(super) fn message(stamp: String, topic: String, payload: &[u8]) -> Result<Vec<Node>> {
    let value = if let Ok(json) = serde_json::from_slice(payload) {
        json
    } else if let Ok(text) = std::str::from_utf8(payload)
        && !text.chars().any(|c| c.is_control() && !c.is_whitespace())
    {
        Value::Text(text.into())
    } else {
        decode_cbor(payload).unwrap_or_else(|_| Value::Bytes(payload.into()))
    };
    let mut nodes = Vec::new();
    flatten(&mut nodes, topic, value, 0)?;
    nodes[0].summary = format!("{stamp}   {}", nodes[0].summary);
    Ok(nodes)
}

#[derive(Default)]
pub(super) struct Tree {
    nodes: VecDeque<Node>,
    messages: VecDeque<usize>,
    first: usize,
    selected: usize,
}

impl Tree {
    fn indices(&self, start: usize, filter: &str) -> impl Iterator<Item = usize> {
        let mut hidden = usize::MAX;
        self.nodes
            .iter()
            .enumerate()
            .skip(start)
            .filter_map(move |(i, node)| {
                if !filter.is_empty() {
                    return node.matches(filter).then_some(self.first + i);
                }
                if node.depth > hidden {
                    return None;
                }
                hidden = if node.folded { node.depth } else { usize::MAX };
                Some(self.first + i)
            })
    }
}

impl Tool {
    pub(super) fn append_tree(&mut self, nodes: Vec<Node>) {
        let tree = &mut self.tree;
        tree.messages.push_back(nodes.len());
        let start = tree.nodes.len();
        tree.nodes.extend(nodes);
        self.visible.extend(tree.indices(start, &self.filter));
        while tree.messages.len() > CAP || tree.nodes.len() > MAX_NODES {
            let n = tree.messages.pop_front().unwrap();
            tree.nodes.drain(..n);
            tree.first += n;
            while self.visible.front().is_some_and(|&i| i < tree.first) {
                self.visible.pop_front();
                self.top = self.top.saturating_sub(1);
                tree.selected = tree.selected.saturating_sub(1);
            }
        }
        if self.follow {
            tree.selected = self.visible.len().saturating_sub(1);
        }
    }

    pub(super) fn tree_search(&mut self) {
        self.tree.selected = 0;
        self.visible = self.tree.indices(0, &self.filter).collect();
    }

    pub(super) fn tree_key(&mut self, key: &str) {
        let tree = &mut self.tree;
        self.follow = false;
        let last = self.visible.len().saturating_sub(1);
        let n = tree.selected;
        tree.selected = match key {
            "up" => n.saturating_sub(1),
            "down" => (n + 1).min(last),
            "prev" => n.saturating_sub(self.page),
            "next" => (n + self.page).min(last),
            "home" => 0,
            "end" => last,
            "left" | "right" | "open" => {
                let Some(&id) = self.visible.get(n) else {
                    return;
                };
                let node = &mut tree.nodes[id - tree.first];
                if node.branch {
                    node.folded = match key {
                        "left" => true,
                        "right" => false,
                        _ => !node.folded,
                    };
                    if !self.filter.is_empty() {
                        self.filter.clear();
                        let mut depth = node.depth;
                        for ancestor in tree.nodes.range_mut(..id - tree.first).rev() {
                            if depth == 0 {
                                break;
                            }
                            if ancestor.depth < depth {
                                ancestor.folded = false;
                                depth = ancestor.depth;
                            }
                        }
                    }
                    self.visible = tree.indices(0, "").collect();
                }
                self.visible.binary_search(&id).unwrap_or(0)
            }
            _ => n,
        };
        self.top = self
            .top
            .min(tree.selected)
            .max((tree.selected + 1).saturating_sub(self.page));
    }

    pub(super) fn tree_view(&mut self, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        self.page = ((height / 26.) as usize).saturating_sub(1).max(1);
        let end = self.visible.len().saturating_sub(self.page);
        self.top = if self.follow { end } else { self.top.min(end) };
        let key_width = (width * 0.42).max(110.);
        let mut body = div().flex().flex_col().overflow_hidden().child(
            row()
                .bg(rgb(0x263751))
                .text_color(rgb(ACCENT))
                .child(cell("Key").w(px(key_width)))
                .child(cell("Type").w(px(100.)))
                .child(cell("Value").flex_1()),
        );
        for (n, &id) in self
            .visible
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.page)
        {
            let node = &self.tree.nodes[id - self.tree.first];
            let icon = if !node.branch {
                "·"
            } else if node.folded {
                "▸"
            } else {
                "▾"
            };
            let label = format!("{}{icon} {}", "  ".repeat(node.depth.min(12)), node.key);
            body = body.child(
                row()
                    .id(("node", id))
                    .cursor_pointer()
                    .bg(rgb(if n == self.tree.selected {
                        0x245268
                    } else if n % 2 == 0 {
                        PANEL
                    } else {
                        0x101a29
                    }))
                    .hover(|s| s.bg(rgb(0x254257)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Ok(pos) = this.visible.binary_search(&id) {
                            this.tree.selected = pos;
                            this.tree_key("open");
                            cx.notify();
                        }
                    }))
                    .child(
                        cell(&label)
                            .w(px(key_width))
                            .text_color(rgb(if node.branch { ACCENT } else { 0xdfe9fa })),
                    )
                    .child(
                        cell(node.kind)
                            .w(px(100.))
                            .text_color(rgb(if node.kind == "null" { MUTED } else { 0xa5b4fc })),
                    )
                    .child(cell(&node.summary).flex_1()),
            );
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Tree, message, read};
    use anyhow::Result;

    #[test]
    fn typed_documents_and_folding() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let data = serde_json::json!({"items":[{"enabled":true,"n":42,"name":"demo"}]});
        for ext in ["json", "cbor"] {
            let file = dir.path().join(format!("doc.{ext}"));
            if ext == "json" {
                std::fs::write(&file, data.to_string())?;
            } else {
                ciborium::into_writer(&data, std::fs::File::create(&file)?)?;
            }
            let mut tree = Tree {
                nodes: read(&file)?.into(),
                ..Default::default()
            };
            assert_eq!(tree.indices(0, "").count(), 3);
            assert_eq!(tree.nodes[1].kind, "array");
            assert_eq!(tree.nodes[3].kind, "bool");
            assert_eq!(tree.nodes[4].kind, "integer");
            assert_eq!(tree.indices(0, "demo").count(), 1);
            tree.nodes[2].folded = false;
            assert_eq!(tree.indices(0, "").count(), 6);
            tree.nodes[0].folded = true;
            assert_eq!(tree.indices(0, "").count(), 1);
        }
        Ok(())
    }

    #[test]
    fn mqtt_payload_types() -> Result<()> {
        let parse = |payload: &[u8]| message("12:05".into(), "sensors/temp".into(), payload);
        let json = parse(br#"{"temp":24.5}"#)?;
        assert_eq!(json[0].key, "sensors/temp");
        assert_eq!(json[1].kind, "float");
        let cbor = parse(&[0xa1, 0x01, 0x42, 0xab, 0xcd])?;
        assert_eq!(cbor[1].kind, "bytes");
        assert_eq!(cbor[1].summary, "0xabcd");
        assert_eq!(parse(b"hello")?[0].kind, "string");
        assert_eq!(parse(&[0xff, 0xfe])?[0].kind, "bytes");
        Ok(())
    }
}
