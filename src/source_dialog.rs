//! Standalone data-source dialog. Only the pipe to Emacs carries form values.
use gpui::{
    component::{
        Theme, ThemeMode,
        input::{Input, InputState},
    },
    *,
};
use serde_json::{Value, json};
use std::io::{self, BufRead};

const FILE: usize = 0;
const HOST: usize = 1;
const PORT: usize = 2;
const USER: usize = 3;
const PASSWORD: usize = 4;
const PATH: usize = 5;
const SCHEMES: [&str; 3] = ["mqtt", "psql", "mysql"];

struct Dialog {
    fields: [Entity<InputState>; 6],
    network: bool,
    scheme: usize,
    tls: bool,
    error: String,
}

impl Dialog {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let defaults = ["", "127.0.0.1", "1883", "", "", "/"];
        let hints = [
            "Local file or TRAMP path",
            "IP or hostname",
            "Port",
            "Optional",
            "Optional",
            "/",
        ];
        let fields = std::array::from_fn(|i| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hints[i])
                    .default_value(defaults[i])
                    .masked(i == PASSWORD)
            })
        });
        fields[FILE].update(cx, |s, cx| s.focus(window, cx));
        Self {
            fields,
            network: false,
            scheme: 0,
            tls: false,
            error: String::new(),
        }
    }

    fn set(&self, i: usize, value: String, w: &mut Window, cx: &mut Context<Self>) {
        self.fields[i].update(cx, |s, cx| s.set_value(value, w, cx));
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let get = |i: usize| self.fields[i].read(cx).value().to_string();
        let request = if self.network {
            let host = get(HOST);
            let port = get(PORT);
            if host.trim().is_empty()
                || host.contains('/')
                || host.contains('@')
                || host.contains(char::is_whitespace)
            {
                self.error = "Enter an IP address or hostname without a scheme.".into();
                cx.notify();
                return;
            }
            let Some(port) = port.parse::<u16>().ok().filter(|p| *p > 0) else {
                self.error = "Port must be between 1 and 65535.".into();
                cx.notify();
                return;
            };
            json!({"scheme":SCHEMES[self.scheme],"host":host,"port":port,"tls":self.tls,
                   "user":get(USER),"password":get(PASSWORD),"path":get(PATH)})
        } else {
            if get(FILE).trim().is_empty() {
                self.error = "Choose a file first.".into();
                cx.notify();
                return;
            }
            json!({"file":get(FILE)})
        };
        println!("{}", request);
        cx.quit();
    }

    fn reply(&mut self, msg: Value, w: &mut Window, cx: &mut Context<Self>) {
        self.error = msg["error"].as_str().unwrap_or_default().into();
        if let Some(file) = msg["file"].as_str() {
            self.set(FILE, file.into(), w, cx);
        }
        if let Some(index) = SCHEMES.iter().position(|&k| msg["scheme"] == k) {
            self.scheme = index;
            self.tls = msg["tls"] == true;
            for (i, key) in [
                (HOST, "host"),
                (PORT, "port"),
                (USER, "user"),
                (PASSWORD, "password"),
                (PATH, "path"),
            ] {
                self.set(i, msg[key].as_str().unwrap_or_default().into(), w, cx);
            }
        }
        w.activate_window();
        cx.notify();
    }

    fn action(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.error.clear();
        match key {
            "File" | "URL" => {
                self.network = key == "URL";
                self.fields[if self.network { HOST } else { FILE }]
                    .update(cx, |s, cx| s.focus(w, cx));
            }
            "Browse" | "Paste URL" => println!("{}", json!({"action":key})),
            "Open" | "Connect" => self.submit(cx),
            "Cancel" => cx.quit(),
            _ => {
                let reset = if let Some(index) = SCHEMES.iter().position(|k| *k == key) {
                    self.scheme = index;
                    true
                } else {
                    self.tls = !self.tls;
                    self.scheme == 0
                        && matches!(self.fields[PORT].read(cx).value().as_ref(), "1883" | "8883")
                };
                if reset {
                    let port = match self.scheme {
                        0 if self.tls => "8883",
                        0 => "1883",
                        1 => "5432",
                        _ => "3306",
                    };
                    self.set(PORT, port.into(), w, cx);
                }
            }
        }
        cx.notify();
    }

    fn button(&self, label: &'static str, active: bool, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id(label)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .h(px(34.))
            .px_4()
            .rounded_md()
            .bg(rgb(if active { 0x5eead4 } else { 0x253751 }))
            .text_color(rgb(if active { 0x102130 } else { 0xdce9fa }))
            .hover(move |s| s.bg(rgb(if active { 0x92f5e4 } else { 0x354f71 })))
            .child(label)
            .on_click(cx.listener(move |this, _, w, cx| this.action(label, w, cx)))
    }

    fn field(&self, i: usize, label: &'static str) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_color(rgb(0xa9bfd8)).child(label))
            .child(Input::new(&self.fields[i]).tab_index(i as isize))
    }
}

impl Render for Dialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = || div().flex().items_center().gap_2();
        let mut form = div().flex().flex_col().gap_3();
        if self.network {
            form = form
                .child(
                    row()
                        .child("Schema")
                        .children(
                            SCHEMES
                                .into_iter()
                                .enumerate()
                                .map(|(i, k)| self.button(k, i == self.scheme, cx)),
                        )
                        .child(div().flex_1())
                        .child(self.button(if self.tls { "✓ TLS" } else { "TLS" }, self.tls, cx)),
                )
                .child(
                    row()
                        .child(self.field(HOST, "URL"))
                        .child(div().w(px(120.)).child(self.field(PORT, "Port"))),
                )
                .child(
                    row()
                        .child(self.field(USER, "User"))
                        .child(self.field(PASSWORD, "Password")),
                )
                .child(self.field(
                    PATH,
                    if self.scheme == 0 {
                        "Path · MQTT topic"
                    } else {
                        "Path · Database"
                    },
                ));
        } else {
            form = form
                .child(
                    row()
                        .items_end()
                        .child(self.field(FILE, "File path"))
                        .child(self.button("Browse", false, cx)),
                )
                .child(
                    div()
                        .text_color(rgb(0x9fb4cd))
                        .child("CSV, TSV, JSON, JSONL, CBOR, SQLite and Parquet"),
                );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .p_6()
            .gap_4()
            .bg(rgb(0x101a29))
            .text_size(px(14.))
            .text_color(rgb(0xe0ebfa))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                match e.keystroke.key.as_str() {
                    "escape" => cx.quit(),
                    "g" if e.keystroke.modifiers.control => cx.quit(),
                    "enter" => this.submit(cx),
                    "tab" if e.keystroke.modifiers.shift => w.focus_prev(cx),
                    "tab" => w.focus_next(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(div().text_size(px(22.)).child("Add data source"))
            .child(
                row()
                    .child(self.button("File", !self.network, cx))
                    .child(self.button("URL", self.network, cx))
                    .child(div().flex_1())
                    .children(self.network.then(|| self.button("Paste URL", false, cx))),
            )
            .child(form.flex_1().justify_center())
            .child(
                div()
                    .h(px(22.))
                    .text_color(rgb(0xffac92))
                    .child(self.error.clone()),
            )
            .child(
                row()
                    .justify_end()
                    .child(self.button("Cancel", false, cx))
                    .child(self.button(if self.network { "Connect" } else { "Open" }, true, cx)),
            )
    }
}

pub fn run() {
    gpui::application()
        .with_assets(gpui::assets::Assets)
        .run(|cx| {
            gpui::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(590.), px(525.)), cx);
            let task = gpui::open_window(
                WindowOptions {
                    kind: WindowKind::Dialog,
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    is_resizable: false,
                    window_min_size: Some(bounds.size),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    window.set_window_title("GPUI · Add data source");
                    cx.new(|cx| Dialog::new(window, cx))
                },
            );
            cx.spawn(async move |cx| {
                let Ok((handle, view)) = task.await else {
                    cx.update(|cx| cx.quit());
                    return;
                };
                let (tx, rx) = async_channel::bounded(4);
                std::thread::spawn(move || {
                    for line in io::stdin().lock().lines().map_while(Result::ok) {
                        if let Ok(msg) = serde_json::from_str::<Value>(&line)
                            && tx.send_blocking(msg).is_err()
                        {
                            break;
                        }
                    }
                });
                while let Ok(msg) = rx.recv().await {
                    if handle
                        .update(cx, |_, w, cx| view.update(cx, |d, cx| d.reply(msg, w, cx)))
                        .is_err()
                    {
                        break;
                    }
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
