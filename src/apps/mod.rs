mod data;
pub(crate) mod stream;
mod tree;

use anyhow::{Result, ensure};
use data::Table;
use gpui::*;
use serde::Deserialize;
use std::{collections::VecDeque, path::Path, time::Duration};

#[derive(PartialEq)]
enum Kind {
    Jtop,
    Tree,
    Data,
    Image,
}
pub struct Options {
    kind: Kind,
    remote: Option<String>,
    path: String,
    host: Option<String>,
    table: Option<String>,
}
impl Options {
    pub fn parse(name: &str) -> Result<Option<Self>> {
        let mut kind = match name {
            "jtop" => Kind::Jtop,
            "mqtt" => Kind::Tree,
            "data" | "postgres" | "mysql" => Kind::Data,
            "image" => Kind::Image,
            _ => return Ok(None),
        };
        let remote = matches!(name, "postgres" | "mysql" | "mqtt").then(|| name.to_owned());
        let arg = |key: &str| std::env::args().find_map(|a| a.strip_prefix(key).map(str::to_owned));
        let path = arg("--path=").unwrap_or_default();
        if name == "data"
            && Path::new(&path).extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("cbor")
            })
        {
            kind = Kind::Tree;
        }
        ensure!(
            matches!(kind, Kind::Jtop | Kind::Data) || remote.is_some() || !path.is_empty(),
            "Missing --path"
        );
        Ok(Some(Self {
            kind,
            remote,
            path,
            host: arg("--host="),
            table: arg("--table="),
        }))
    }
}
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Control {
    Connect { request: serde_json::Value },
    Navigate { key: String },
    Filter { text: String },
}
pub(crate) enum Update {
    End,
    Status(String),
    Sample(Vec<String>),
    Data(Table),
    Nodes(Vec<tree::Node>),
}

fn send_catalog(catalog: &[[String; 2]]) {
    println!(
        "event {}",
        serde_json::json!({"action":"catalog","value":serde_json::to_string(catalog).unwrap()})
    );
}

const CAP: usize = 50_000;
struct SavedGrid {
    table: Table,
    visible: VecDeque<usize>,
    filter: String,
    top: usize,
    column: usize,
    ascending: bool,
}

pub struct Tool {
    options: Options,
    stream: Option<stream::Stream>,
    status: String,
    ended: bool,
    sample: Vec<String>,
    history: VecDeque<u32>,
    gpu_history: VecDeque<u32>,
    table: Table,
    tree: tree::Tree,
    saved: Option<SavedGrid>,
    visible: VecDeque<usize>,
    filter: String,
    top: usize,
    column: usize,
    page: usize,
    follow: bool,
    ascending: bool,
    zoom: f32,
    pan: Point<Pixels>,
    drag: Option<Point<Pixels>>,
}

impl Tool {
    pub fn new(options: Options, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = async_channel::bounded(4096);
        let mut status = "Loading…".to_owned();
        let mut source = None;
        let follow = options.remote.as_deref() == Some("mqtt");
        if let Some(kind) = &options.remote {
            match stream::remote(kind, tx) {
                Ok(child) => source = Some(child),
                Err(e) => status = e.to_string(),
            }
        } else {
            match options.kind {
                Kind::Image => status.clear(),
                Kind::Data if options.path.is_empty() => status = "Press + to add a source".into(),
                Kind::Data | Kind::Tree => {
                    let structured = options.kind == Kind::Tree;
                    let file = options.path.clone();
                    let table = options.table.clone();
                    std::thread::spawn(move || {
                        let update = if structured {
                            tree::read(Path::new(&file)).map(Update::Nodes)
                        } else {
                            Table::read(Path::new(&file), table.as_deref()).map(Update::Data)
                        };
                        let _ = tx.send_blocking(
                            update.unwrap_or_else(|e| Update::Status(e.to_string())),
                        );
                    });
                }
                Kind::Jtop => match stream::open(&options, tx) {
                    Ok(child) => {
                        source = Some(child);
                        status = "Waiting for samples…".into();
                    }
                    Err(e) => status = e.to_string(),
                },
            }
        }
        cx.spawn(async move |this, cx| {
            while let Ok(update) = rx.recv().await {
                if this
                    .update(cx, |view, cx| {
                        view.accept(update);
                        for _ in 0..8192 {
                            let Ok(next) = rx.try_recv() else { break };
                            view.accept(next);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(32))
                    .await;
            }
        })
        .detach();
        Self {
            options,
            stream: source,
            status,
            ended: false,
            sample: vec![],
            history: VecDeque::new(),
            gpu_history: VecDeque::new(),
            table: Table::default(),
            tree: tree::Tree::default(),
            saved: None,
            visible: VecDeque::new(),
            filter: String::new(),
            top: 0,
            column: 0,
            page: 1,
            follow,
            ascending: true,
            zoom: 1.,
            pan: Point::default(),
            drag: None,
        }
    }

    fn accept(&mut self, update: Update) {
        match update {
            Update::End => {
                if self.options.remote.is_some() {
                    self.stream.take();
                }
                self.ended = true;
                self.follow = false;
            }
            Update::Status(msg) => {
                if !self.ended || self.options.remote.is_none() {
                    self.status = msg;
                }
            }
            Update::Sample(lines) => {
                self.status.clear();
                for (name, history) in [("CPU", &mut self.history), ("GPU", &mut self.gpu_history)]
                {
                    if let Some((_, value, _)) = lines
                        .iter()
                        .filter_map(|s| stream::metric(s))
                        .find(|m| m.0.starts_with(name))
                    {
                        history.push_back(value);
                        if history.len() > 60 {
                            history.pop_front();
                        }
                    }
                }
                self.sample = lines;
            }
            Update::Nodes(nodes) => {
                if self.options.remote.is_none() {
                    self.status = format!("{} nodes", nodes.len());
                }
                self.append_tree(nodes);
            }
            Update::Data(table) => {
                if !table.catalog.is_empty() {
                    send_catalog(&table.catalog);
                }
                self.status = table.note.clone();
                self.table = table;
                self.search();
            }
        }
    }
    fn search(&mut self) {
        self.top = 0;
        if self.options.kind == Kind::Tree {
            self.tree_search();
            return;
        }
        self.visible = {
            self.table
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    self.filter.is_empty()
                        || r.iter().any(|s| s.to_lowercase().contains(&self.filter))
                })
                .map(|(i, _)| i)
                .collect()
        };
    }
    pub fn control(&mut self, cmd: Control, cx: &mut Context<Self>) {
        match cmd {
            Control::Connect { request } => {
                if self.options.remote.is_some()
                    && let Some(input) = self.stream.as_mut().and_then(|s| s.0.stdin.take())
                {
                    std::thread::spawn(move || {
                        let _ = serde_json::to_writer(input, &request);
                    });
                }
            }
            Control::Filter { text } => {
                self.filter = text.to_lowercase();
                self.search();
            }
            Control::Navigate { key } => self.navigate(&key),
        }
        cx.notify();
    }

    fn navigate(&mut self, key: &str) {
        if self.options.kind == Kind::Tree && !matches!(key, "stop" | "follow") {
            self.tree_key(key);
            return;
        }
        if self.options.kind == Kind::Image {
            match key {
                "in" => self.zoom = (self.zoom * 1.25).min(32.),
                "out" => self.zoom = (self.zoom / 1.25).max(0.05),
                "left" => self.pan.x += px(48.),
                "right" => self.pan.x -= px(48.),
                "up" => self.pan.y += px(48.),
                "down" => self.pan.y -= px(48.),
                "reset" => {
                    self.zoom = 1.;
                    self.pan = Point::default();
                }
                _ => (),
            }
            return;
        }
        match key {
            "stop" if self.options.remote.as_deref() == Some("mqtt") => {
                self.stream.take();
                self.status = "Stopped".into();
                self.ended = true;
                self.follow = false;
            }
            "columns" if self.options.kind == Kind::Data && !self.table.header.is_empty() => {
                if let Some(data) = self.saved.take() {
                    self.table = data.table;
                    self.visible = data.visible;
                    self.filter = data.filter;
                    self.top = data.top;
                    self.column = data.column;
                    self.ascending = data.ascending;
                } else {
                    let columns = self.table.schema();
                    self.saved = Some(SavedGrid {
                        table: std::mem::replace(&mut self.table, columns),
                        visible: std::mem::take(&mut self.visible),
                        filter: std::mem::take(&mut self.filter),
                        top: self.top,
                        column: std::mem::take(&mut self.column),
                        ascending: std::mem::replace(&mut self.ascending, true),
                    });
                    self.search();
                }
                self.status = self.table.note.clone();
            }
            "follow" if self.options.remote.as_deref() == Some("mqtt") => {
                self.follow = !self.follow
            }
            "left" => self.column = self.column.saturating_sub(1),
            "right" => {
                self.column = (self.column + 1).min(if self.options.kind == Kind::Data {
                    self.table.header.len().saturating_sub(1)
                } else {
                    1024
                })
            }
            "sort" if self.options.kind == Kind::Data => {
                let rows = &self.table.rows;
                let column = self.column;
                self.visible.make_contiguous().sort_by(|a, b| {
                    let cell = |i: usize| rows[i].get(column).map(String::as_str).unwrap_or("");
                    let (a, b) = (cell(*a), cell(*b));
                    let order = match (a.parse::<f64>(), b.parse::<f64>()) {
                        (Ok(x), Ok(y)) => x.total_cmp(&y),
                        (Ok(_), _) => std::cmp::Ordering::Less,
                        (_, Ok(_)) => std::cmp::Ordering::Greater,
                        _ => a.cmp(b),
                    };
                    if self.ascending {
                        order
                    } else {
                        order.reverse()
                    }
                });
                self.top = 0;
                self.ascending = !self.ascending;
            }
            "up" | "down" | "prev" | "next" | "home" | "end" => {
                self.follow = false;
                self.top = match key {
                    "up" => self.top.saturating_sub(1),
                    "down" => self.top + 1,
                    "prev" => self.top.saturating_sub(self.page),
                    "next" => self.top + self.page,
                    "home" => 0,
                    _ => self.visible.len(),
                };
            }
            _ => (),
        }
    }
}

pub(crate) fn row() -> Div {
    div()
        .flex()
        .items_center()
        .h(px(26.))
        .flex_none()
        .whitespace_nowrap()
        .overflow_hidden()
}
fn cell(value: &str) -> Div {
    div()
        .w(px(165.))
        .flex_none()
        .truncate()
        .px_2()
        .child(value.replace(['\n', '\r'], " "))
}
pub(crate) const ACCENT: u32 = 0x5eead4;
pub(crate) const MUTED: u32 = 0x9faec6;
pub(crate) const PANEL: u32 = 0x192638;

impl Tool {
    fn dashboard(&self) -> Div {
        let mut body = div().flex().flex_col().gap_1();
        for (label, history, color) in [
            ("CPU", &self.history, ACCENT),
            ("GPU", &self.gpu_history, 0xa5b4fc),
        ] {
            if history.is_empty() {
                continue;
            }
            body = body.child(
                row()
                    .gap(px(3.))
                    .items_end()
                    .child(div().w(px(64.)).text_color(rgb(color)).child(label))
                    .children(history.iter().map(|v| {
                        div()
                            .w(px(7.))
                            .h(px(2. + *v as f32 * 0.22))
                            .rounded_sm()
                            .bg(rgb(color))
                    })),
            );
        }
        let mut processes = false;
        for line in &self.sample {
            if line == "PID CPU% MEM% PROCESS" {
                processes = true;
            }
            if processes {
                let mut fields = line.split_whitespace();
                let mut r = row();
                for w in [95., 85., 85.] {
                    r = r.child(
                        div()
                            .w(px(w))
                            .flex_none()
                            .child(fields.next().unwrap_or_default().to_owned()),
                    );
                }
                r = r.child(fields.collect::<Vec<_>>().join(" "));
                if line.starts_with("PID") {
                    r = r.bg(rgb(PANEL)).text_color(rgb(ACCENT));
                }
                body = body.child(r);
            } else if let Some((label, value, detail)) = stream::metric(line) {
                body = body.child(
                    row()
                        .gap_3()
                        .h(px(36.))
                        .child(div().w(px(60.)).child(label.to_owned()))
                        .child(
                            div()
                                .w(relative(0.35))
                                .h(px(9.))
                                .rounded_full()
                                .bg(rgb(0x30415a))
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .w(relative(value.min(100) as f32 / 100.))
                                        .bg(rgb(if value >= 90 { 0xf59e80 } else { ACCENT })),
                                ),
                        )
                        .child(format!("{value:3}%"))
                        .child(div().text_color(rgb(MUTED)).child(if label == "GPU" {
                            "Jetson".to_owned()
                        } else {
                            detail.to_owned()
                        })),
                );
                if line.contains("GR3D_FREQ") {
                    body = body.child(div().text_color(rgb(MUTED)).child(line.clone()));
                }
            } else {
                body = body.child(row().child(line.clone()).text_color(rgb(0xc5d1e3)));
            }
        }
        body
    }

    fn grid(&mut self, width: f32, height: f32) -> Div {
        let data = self.options.kind == Kind::Data;
        self.page = ((height / 26.) as usize)
            .saturating_sub(usize::from(data) + usize::from(data && !self.table.types.is_empty()))
            .max(1);
        let end = self.visible.len().saturating_sub(self.page);
        self.top = if self.follow { end } else { self.top.min(end) };
        let columns = (width / 165.).ceil() as usize;
        let mut body = div().flex().flex_col().overflow_hidden();
        if data {
            body = body.child(
                row()
                    .bg(rgb(0x263751))
                    .text_color(rgb(ACCENT))
                    .child(div().w(px(72.)).flex_none().child("  #"))
                    .children(
                        self.table
                            .header
                            .iter()
                            .skip(self.column)
                            .take(columns)
                            .map(|s| cell(s)),
                    ),
            );
            if !self.table.types.is_empty() {
                body = body.child(
                    row()
                        .bg(rgb(0x192c43))
                        .text_color(rgb(0xa5b4fc))
                        .child(div().w(px(72.)).flex_none().child("  Type"))
                        .children(
                            self.table
                                .types
                                .iter()
                                .skip(self.column)
                                .take(columns)
                                .map(|s| cell(s)),
                        ),
                );
            }
        }
        for &i in self.visible.iter().skip(self.top).take(self.page) {
            let mut r = row().child(
                div()
                    .px_2()
                    .w(px(72.))
                    .flex_none()
                    .text_color(rgb(MUTED))
                    .child((i + 1).to_string()),
            );
            if i % 2 == 0 {
                r = r.bg(rgb(PANEL));
            }
            r = r.children(
                self.table.rows[i]
                    .iter()
                    .skip(self.column)
                    .take(columns)
                    .map(|s| cell(s)),
            );
            body = body.child(r);
        }
        body
    }
}

impl Render for Tool {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let width = (f32::from(size.width) - 32.).max(1.);
        let height = (f32::from(size.height) - 102.).max(1.);
        let (title, keys) = match self.options.kind {
            Kind::Image => ("IMAGE", "+ / −  zoom    0  fit    drag  pan"),
            Kind::Tree if self.options.remote.is_some() => (
                "MQTT",
                "RET  fold   ← →   i  topic   /  filter   f  follow   p  stop",
            ),
            Kind::Tree => (
                "TREE",
                "↑ ↓  select    RET  toggle    ← →  fold / expand    /  filter",
            ),
            Kind::Data if self.options.remote.is_some() => (
                "SQL",
                "t  table    d  schema / data    i  SELECT    s  sort    /  filter",
            ),
            Kind::Data
                if !self.table.catalog.is_empty()
                    || self
                        .saved
                        .as_ref()
                        .is_some_and(|grid| !grid.table.catalog.is_empty()) =>
            {
                (
                    "SQLITE",
                    "t  table    d  schema / data    s  sort    /  filter",
                )
            }
            Kind::Data if self.options.path.is_empty() => {
                ("DATA", "File   SQLite   PostgreSQL   MySQL   MQTT   URL")
            }
            Kind::Data => (
                "DATA",
                "d  schema / data    ← →  column    s  sort    /  filter",
            ),
            Kind::Jtop => ("JTOP", "CPU / GPU · last 60 samples"),
        };
        let content = match self.options.kind {
            Kind::Image => {
                let w = width * self.zoom;
                let h = height * self.zoom;
                div()
                    .relative()
                    .w(px(width))
                    .h(px(height))
                    .overflow_hidden()
                    .child(
                        img(std::path::PathBuf::from(&self.options.path))
                            .absolute()
                            .left(px((width - w) / 2.) + self.pan.x)
                            .top(px((height - h) / 2.) + self.pan.y)
                            .w(px(w))
                            .h(px(h))
                            .object_fit(ObjectFit::Contain)
                            .with_fallback(|| {
                                div().child("Cannot decode image").into_any_element()
                            }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                            this.drag = Some(event.position)
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(MouseButton::Left) {
                            if let Some(old) = this.drag.replace(e.position) {
                                this.pan = point(
                                    this.pan.x + e.position.x - old.x,
                                    this.pan.y + e.position.y - old.y,
                                );
                                cx.notify();
                            }
                        } else {
                            this.drag = None
                        }
                    }))
                    .into_any_element()
            }
            Kind::Jtop => div()
                .id("metrics")
                .overflow_y_scroll()
                .flex_1()
                .child(self.dashboard())
                .into_any_element(),
            Kind::Tree => self.tree_view(width, height, cx).into_any_element(),
            _ => self.grid(width, height).into_any_element(),
        };
        let detail = match self.options.kind {
            Kind::Image => format!("{:.0}% of fit", self.zoom * 100.),
            Kind::Jtop => self
                .options
                .host
                .clone()
                .unwrap_or_else(|| "localhost".into()),
            _ => format!(
                "{} / {}   {}   {}",
                (self.top + self.page).min(self.visible.len()),
                self.visible.len(),
                if self.follow { "FOLLOW" } else { "" },
                self.filter
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .p(px(16.))
            .bg(rgb(0x101a29))
            .text_color(rgb(0xdfe9fa))
            .font_family("monospace")
            .text_size(px(14.))
            .child(
                row()
                    .gap_4()
                    .child(div().text_color(rgb(ACCENT)).child(title))
                    .child(detail)
                    .child(div().text_color(rgb(0xfacc75)).child(self.status.clone())),
            )
            .child(
                row()
                    .text_color(rgb(MUTED))
                    .child(format!("{keys}    g  reload    q  close")),
            )
            .child(div().h(px(12.)).flex_none())
            .child(content)
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                if this.options.kind == Kind::Jtop {
                    return;
                }
                let up = e.delta.pixel_delta(px(24.)).y > px(0.);
                let key = match (this.options.kind == Kind::Image, up) {
                    (true, true) => "in",
                    (true, false) => "out",
                    (false, true) => "up",
                    (false, false) => "down",
                };
                this.navigate(key);
                cx.notify();
            }))
    }
}
