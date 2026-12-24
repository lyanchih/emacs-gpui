pub(crate) mod stream;

use anyhow::{Result, ensure};
use gpui::*;
use serde::Deserialize;
use std::{collections::VecDeque, time::Duration};

#[derive(PartialEq)]
enum Kind {
    Jtop,
    Image,
}
pub struct Options {
    kind: Kind,
    path: String,
    host: Option<String>,
}
impl Options {
    pub fn parse(name: &str) -> Result<Option<Self>> {
        let kind = match name {
            "jtop" => Kind::Jtop,
            "image" => Kind::Image,
            _ => return Ok(None),
        };
        let arg = |key: &str| std::env::args().find_map(|a| a.strip_prefix(key).map(str::to_owned));
        let path = arg("--path=").unwrap_or_default();
        ensure!(
            matches!(kind, Kind::Jtop) || !path.is_empty(),
            "Missing --path"
        );
        Ok(Some(Self {
            kind,
            path,
            host: arg("--host="),
        }))
    }
}
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Control {
    Navigate {
        key: String,
    },
    Edit {
        tab: usize,
        action: String,
        text: String,
    },
    Filter {
        text: String,
    },
}
pub(crate) enum Update {
    Status(String),
    Sample(Vec<String>),
}

pub struct Tool {
    options: Options,
    _stream: Option<stream::Stream>,
    status: String,
    sample: Vec<String>,
    history: VecDeque<u32>,
    gpu_history: VecDeque<u32>,
    zoom: f32,
    pan: Point<Pixels>,
    drag: Option<Point<Pixels>>,
}

impl Tool {
    pub fn new(options: Options, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = async_channel::bounded(4096);
        let status;
        let mut source = None;
        match options.kind {
            Kind::Image => status = String::new(),
            Kind::Jtop => match stream::open(&options, tx) {
                Ok(child) => {
                    source = Some(child);
                    status = "Waiting for samples…".into();
                }
                Err(e) => status = e.to_string(),
            },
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
            _stream: source,
            status,
            sample: vec![],
            history: VecDeque::new(),
            gpu_history: VecDeque::new(),
            zoom: 1.,
            pan: Point::default(),
            drag: None,
        }
    }

    fn accept(&mut self, update: Update) {
        match update {
            Update::Status(msg) => self.status = msg,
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
        }
    }
    pub fn control(&mut self, cmd: Control, cx: &mut Context<Self>) {
        if let Control::Navigate { key } = cmd {
            self.navigate(&key);
        }

        cx.notify();
    }

    fn navigate(&mut self, key: &str) {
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
}
impl Render for Tool {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let width = (f32::from(size.width) - 32.).max(1.);
        let height = (f32::from(size.height) - 102.).max(1.);
        let (title, keys) = match self.options.kind {
            Kind::Image => ("IMAGE", "+ / −  zoom    0  fit    drag  pan"),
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
        };
        let detail = match self.options.kind {
            Kind::Image => format!("{:.0}% of fit", self.zoom * 100.),
            Kind::Jtop => self
                .options
                .host
                .clone()
                .unwrap_or_else(|| "localhost".into()),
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
                this.navigate(if up { "in" } else { "out" });
                cx.notify();
            }))
    }
}
