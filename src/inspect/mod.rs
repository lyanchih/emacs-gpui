//! Shared keyboard, selection, search and Emacs actions for interactive tools.
mod browser;
mod git;

use crate::{
    Command,
    apps::{ACCENT, Control, MUTED, PANEL, row},
    preview::Action,
};
use browser::Sheet;
use gpui::*;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Git,
    Json,
    Cbor,
}

#[derive(Clone)]
pub struct Options {
    kind: Kind,
    path: String,
    hosts: Vec<String>,
    input: bool,
}
impl Options {
    pub fn parse(name: &str) -> Option<Self> {
        let kind = match name {
            "git" => Kind::Git,
            "json" => Kind::Json,
            "cbor" => Kind::Cbor,
            _ => return None,
        };
        let arg = |prefix: &str| {
            std::env::args().find_map(|s| s.strip_prefix(prefix).map(str::to_string))
        };
        Some(Self {
            kind,
            path: arg("--path=").unwrap_or_default(),
            hosts: std::env::args()
                .filter_map(|s| s.strip_prefix("--host=").map(str::to_string))
                .collect(),
            input: std::env::args().any(|s| s == "--input"),
        })
    }
}

struct Event;
impl Event {
    fn send(action: &str, value: &str) {
        println!(
            "event {}",
            serde_json::json!({"action":action,"value":value})
        );
    }
    fn loaded() {
        Self::send("loaded", "");
    }
    fn error(msg: &str) {
        Self::send("error", msg);
    }
}

fn accent(s: &str) -> Div {
    div().text_color(rgb(ACCENT)).child(s.to_owned())
}
fn muted(s: &str) -> Div {
    div().text_color(rgb(MUTED)).child(s.to_owned())
}

pub struct Inspector {
    options: Options,
    generation: u64,
    input: String,
    status: String,
    sheets: Vec<Sheet>,
    tab: usize,
    filter: String,
    visible: Vec<usize>,
    page: usize,
    top: usize,
    selected: usize,
    git_return: Option<git::ReturnPoint>,
}

impl Inspector {
    pub fn new(options: Options, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            options,
            generation: 0,
            input: String::new(),
            status: "Loading…".into(),
            sheets: vec![],
            tab: 0,
            filter: String::new(),
            visible: vec![],
            page: 1,
            top: 0,
            selected: 0,
            git_return: None,
        };
        if !view.options.input {
            view.load(cx);
        }
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let options = self.options.clone();
        let text = self.input.clone();
        self.generation += 1;
        let request = self.generation;
        self.status = "Loading…".into();
        cx.spawn(async move |this, cx| {
            let result = blocking::unblock(move || browser::load(&options, &text)).await;
            let _ = this.update(cx, |view, cx| {
                if request != view.generation {
                    return;
                }
                match result {
                    Ok(sheets) => {
                        if !sheets.is_empty() {
                            view.sheets = sheets;
                            view.tab = 0;
                            view.filter.clear();
                            view.reindex(true);
                        }
                        view.status.clear();
                        Event::loaded();
                    }
                    Err(err) => {
                        view.status = format!("{err:#}");
                        Event::error(&view.status);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn command(&mut self, cmd: Command, cx: &mut Context<Self>) {
        match cmd {
            Command::Tool(Control::Navigate { key }) => self.navigate(&key, cx),
            Command::Tool(Control::Filter { text }) => {
                self.filter = text;
                self.reindex(true);
            }
            Command::Content(Action::Document { text }) if self.options.kind == Kind::Json => {
                self.input = text;
                self.load(cx);
            }
            _ => (),
        }
        cx.notify();
    }
    fn reindex(&mut self, reset: bool) {
        if let Some(sheet) = self.sheets.get(self.tab) {
            self.visible = sheet.visible(&self.filter);
            if reset {
                self.selected = 0;
                self.top = 0;
            }
            self.clamp_selection();
        }
    }
    fn clamp_selection(&mut self) {
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
        self.top = self
            .top
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(self.page))
            .min(self.visible.len().saturating_sub(self.page));
    }

    fn navigate(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.sheets.is_empty() {
            return;
        }
        if self.options.kind == Kind::Git && self.git_key(key, cx) {
            return;
        }
        match key {
            "tab" => {
                self.tab = (self.tab + 1) % self.sheets.len();
                self.reindex(true);
            }
            "up" => self.selected = self.selected.saturating_sub(1),
            "down" => self.selected += 1,
            "prev" => self.selected = self.selected.saturating_sub(self.page),
            "next" => self.selected += self.page,
            "home" => self.selected = 0,
            "end" => self.selected = self.visible.len().saturating_sub(1),
            _ => {
                let Some(&i) = self.visible.get(self.selected) else {
                    return;
                };
                let entry = &mut self.sheets[self.tab].entries[i];
                match (self.options.kind, key) {
                    (_, "copy") => Event::send("copy", &entry.value),
                    (_, "value") if !entry.branch => {
                        Event::send("copy", entry.cells.last().unwrap())
                    }
                    (Kind::Json | Kind::Cbor, "open" | "left" | "right") if entry.branch => {
                        entry.collapsed = match key {
                            "left" => true,
                            "right" => false,
                            _ => !entry.collapsed,
                        };
                        self.reindex(false);
                    }

                    _ => (),
                }
            }
        }
        self.clamp_selection();
    }
}

fn column(value: &str, fraction: f32, color: u32) -> Div {
    let end = value.floor_char_boundary(value.len().min(1024));
    div()
        .w(relative(fraction))
        .px_2()
        .flex_none()
        .text_color(rgb(color))
        .truncate()
        .child(
            value[..end]
                .replace('\n', "↵")
                .replace('\r', "")
                .replace('\t', "→"),
        )
}

impl Inspector {
    fn table(&self, sheet: &Sheet, compact: bool, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_col().flex_1().min_h_0().overflow_hidden();
        let position = if self.visible.is_empty() {
            0
        } else {
            self.selected + 1
        };
        if !compact {
            body = body
                .child(
                    row()
                        .gap_3()
                        .child(accent(&sheet.title))
                        .child(muted(&format!("{} / {}", position, self.visible.len()))),
                )
                .child(row().child(muted(sheet.keys)));
        }
        body = body.child(
            row().bg(rgb(PANEL)).rounded_sm().children(
                sheet
                    .columns
                    .iter()
                    .map(|(name, w)| column(name, *w, MUTED)),
            ),
        );
        for (n, &i) in self
            .visible
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.page)
        {
            let entry = &sheet.entries[i];
            let selected = self.selected == n;
            let patch = self.git_return.is_some();
            let marker = if patch && entry.depth == 3 {
                entry.cells[2].as_bytes()[0]
            } else {
                0
            };
            let mut line = row()
                .id(("entry", n))
                .cursor_pointer()
                .bg(rgb(if selected {
                    0x204359
                } else if marker == b'+' {
                    0x10362f
                } else if marker == b'-' {
                    0x402332
                } else if patch && entry.depth < 2 {
                    PANEL
                } else if n % 2 == 0 {
                    0x132033
                } else {
                    0x101a29
                }))
                .hover(|style| style.bg(rgb(0x254257)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = n;
                    this.clamp_selection();
                    cx.notify();
                }));
            for (j, ((_, w), value)) in sheet.columns.iter().zip(&entry.cells).enumerate() {
                let color = if j == 0 {
                    ACCENT
                } else if j == 1 {
                    0xa5b4fc
                } else {
                    0xdce7f8
                };
                if patch && j == 2 {
                    let color = match marker {
                        b'+' => 0x91efb6,
                        b'-' => 0xff9caa,
                        _ if entry.depth == 2 => 0x97bcff,
                        _ if entry.depth < 2 => ACCENT,
                        _ => 0xdce7f8,
                    };
                    let icon = if !entry.branch {
                        ""
                    } else if entry.collapsed {
                        "▸ "
                    } else {
                        "▾ "
                    };
                    let label = format!("{}{icon}{}", "  ".repeat(entry.depth.min(2)), value);
                    line = line.child(column(&label, *w, color));
                } else if j == 0 && self.options.kind != Kind::Git {
                    let marker = if !entry.branch {
                        "·"
                    } else if entry.collapsed {
                        "▸"
                    } else {
                        "▾"
                    };
                    let key = format!("{}{marker} {value}", "  ".repeat(entry.depth.min(10)));
                    line = line.child(column(&key, *w, color));
                } else {
                    line = line.child(column(value, *w, color));
                }
            }
            body = body.child(line);
        }
        if compact {
            return body;
        }
        if let Some(&i) = self.visible.get(self.selected) {
            let entry = &sheet.entries[i];
            let detail = if self.git_return.is_some() && entry.depth > 0 {
                sheet
                    .files
                    .range(..=i)
                    .next_back()
                    .map(|(_, file)| file.path.clone())
                    .unwrap_or_default()
            } else if self.options.kind != Kind::Git && entry.value.is_empty() {
                "(root)".into()
            } else {
                let last = entry.cells.last().unwrap();
                format!(
                    "{}    {}",
                    entry.value.chars().take(300).collect::<String>(),
                    last.chars().take(600).collect::<String>()
                )
            };
            body = body.child(div().flex_1());
            body = body.child(
                div()
                    .h(px(54.))
                    .flex_none()
                    .overflow_hidden()
                    .pt_2()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(detail),
            );
        } else {
            body = body.child(div().mt_4().child(muted("No matching entries")));
        }
        body
    }
}

impl Render for Inspector {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = f32::from(window.viewport_size().height);
        let compact = height < 225.;
        let reserve = if compact { 42. } else { 194. };
        self.page = (((height - reserve) / 26.) as usize).max(1);
        self.clamp_selection();
        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .p(px(if compact { 6. } else { 16. }))
            .bg(rgb(0x101a29))
            .text_color(rgb(0xdfe9fa))
            .font_family("monospace")
            .text_size(px(14.));
        let mut help = "↑ ↓ select   / filter   c copy   g reload   q close".to_string();
        if let Some(sheet) = self.sheets.get(self.tab) {
            if !self.filter.is_empty() {
                help = format!("Filter {}   ·   {help}", self.filter);
            }
            body = body
                .child(self.table(sheet, compact, cx))
                .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                    if e.delta.pixel_delta(px(24.)).y > px(0.) {
                        this.selected = this.selected.saturating_sub(3);
                    } else {
                        this.selected += 3;
                    }
                    this.clamp_selection();
                    cx.notify();
                }));
        } else {
            body = body.child(div().flex_1());
        }
        if !self.status.is_empty() {
            body = body.child(
                div()
                    .flex_none()
                    .max_h(px(90.))
                    .overflow_hidden()
                    .text_color(rgb(0xfbc58b))
                    .child(self.status.clone()),
            );
        }
        if compact {
            body
        } else {
            body.child(row().child(muted(&help)))
        }
    }
}
