//! GPUI owns the tabs and toolbar. WebKit runs its GTK loop in a child process.
pub mod browser;

use crate::{
    Command, Embed,
    apps::{ACCENT, Control, PANEL},
};
use gpui::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Stdio},
};

#[derive(serde::Deserialize, PartialEq)]
struct Block {
    question: bool,
    text: String,
}

#[derive(Default)]
struct Tab {
    browser: bool,
    login: bool,
    draft: String,
    cursor: usize,
    pending: bool,
    status: String,
    blocks: Vec<Block>,
    selected: usize,
    scroll: ScrollHandle,
    id: usize,
    title: String,
    origin: String,
}

pub struct Google {
    child: Option<Child>,
    tabs: Vec<Tab>,
    current: usize,
    serial: usize,
    list: bool,
    typing: bool,
    geometry: Option<(u32, u16, u16, u16)>,
    error: Option<String>,
}

impl Google {
    fn empty() -> Self {
        Self {
            child: None,
            tabs: vec![],
            current: 0,
            serial: 0,
            list: false,
            typing: false,
            geometry: None,
            error: None,
        }
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut app = Self::empty();
        if let Err(err) = app.start(cx) {
            app.error = Some(err.to_string());
        }
        app
    }

    fn start(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .arg("--format=google-web")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let out = child.stdout.take().unwrap();
        self.child = Some(child);
        let (tx, rx) = async_channel::bounded(32);
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(event) = serde_json::from_str::<Value>(&line)
                    && tx.send_blocking(event).is_err()
                {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this
                    .update(cx, |app, cx| {
                        if let Some(key) = event["shortcut"].as_str() {
                            println!("event {}", json!({"action":"shortcut","value":key}));
                        }
                        if let Some(key) = event["key"].as_str() {
                            app.navigate(key);
                        }
                        if let Some(typing) = event["typing"].as_bool()
                            && app.tabs.get(app.current).is_some_and(|t| t.browser)
                        {
                            app.typing = typing;
                            if let Some(tab) = app.tabs.get(app.current) {
                                let id = if typing && tab.origin == "https://www.google.com" {
                                    tab.id.to_string()
                                } else {
                                    String::new()
                                };
                                println!("event {}", json!({"action":"google-input","value":id}));
                            }
                        }
                        if let Some(tab) = app.tabs.iter_mut().find(|t| event["id"] == t.id) {
                            if let Some(result) = event.get("submission") {
                                tab.pending = false;
                                if result["sent"] == true {
                                    tab.draft.clear();
                                    tab.cursor = 0;
                                    tab.status = "Sent · waiting for Google…".into();
                                } else {
                                    tab.status =
                                        result["error"].as_str().unwrap_or("Check Browser").into();
                                }
                            }
                            if let Some(blocks) = event.get("blocks")
                                && let Ok(blocks) =
                                    serde_json::from_value::<Vec<Block>>(blocks.clone())
                                && blocks != tab.blocks
                            {
                                let follow = tab.selected + 1 >= tab.blocks.len();
                                tab.blocks = blocks;
                                if tab.status.starts_with("Sent") {
                                    tab.status.clear();
                                }
                                let last = tab.blocks.len().saturating_sub(1);
                                tab.selected = if follow { last } else { tab.selected.min(last) };
                                if follow {
                                    tab.scroll.scroll_to_bottom();
                                }
                            }
                            if let Some(title) = event["title"].as_str().filter(|s| !s.is_empty()) {
                                tab.title = title.to_owned();
                            }
                            if let Some(origin) = event["origin"].as_str() {
                                tab.origin = origin.to_owned();
                            }
                        }
                        if event["loaded"] == true {
                            println!("event {}", json!({"action":"loaded","value":""}));
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |app, cx| {
                app.error = Some("WebKit stopped. See *GPUI log*.".into());
                cx.notify();
            });
        })
        .detach();
        self.navigate("new");
        Ok(())
    }

    fn send(&mut self, msg: Value) {
        if let Some(input) = self.child.as_mut().and_then(|p| p.stdin.as_mut())
            && let Err(e) = writeln!(input, "{msg}")
        {
            self.error = Some(e.to_string());
        }
    }
    fn key(&mut self, key: &str) {
        self.send(json!({"op":"navigate","key":key}));
    }
    fn navigate(&mut self, key: &str) {
        if self.error.is_some() {
            return;
        }
        let count = self.tabs.len();
        if count > 0 {
            let tab = &mut self.tabs[self.current];
            if key == "browser" && !tab.login {
                tab.browser = !tab.browser;
                self.geometry = None;
                self.typing = false;
                println!("event {}", json!({"action":"google-compose","value":""}));
                return self.key("read");
            }
            if !tab.browser {
                match key {
                    "ask" if !tab.pending => {
                        self.typing = true;
                        let data = json!({"id":tab.id,"text":tab.draft,"cursor":tab.cursor});
                        println!(
                            "event {}",
                            json!({"action":"google-compose","value":data.to_string()})
                        );
                        return;
                    }
                    "ask" => return,
                    "send" if !tab.pending && !tab.draft.trim().is_empty() => {
                        tab.pending = true;
                        tab.status = "Sending…".into();
                        let msg = json!({"op":"edit","tab":tab.id,"action":"send-prompt","text":tab.draft});
                        self.send(msg);
                        return self.navigate("read");
                    }
                    "send" => return,
                    "copy" => {
                        if let Some(block) = tab.blocks.get(tab.selected) {
                            println!("event {}", json!({"action":"copy","value":block.text}));
                        }
                        return;
                    }
                    "up" | "down" | "next-turn" | "prev-turn" | "home" | "end" | "next"
                    | "prev" => {
                        let i = tab.selected;
                        let last = tab.blocks.len().saturating_sub(1);
                        tab.selected = match key {
                            "home" => 0,
                            "end" => last,
                            "next-turn" => (i + 1..tab.blocks.len())
                                .find(|&n| tab.blocks[n].question)
                                .unwrap_or(last),
                            "prev-turn" => {
                                (0..i).rev().find(|&n| tab.blocks[n].question).unwrap_or(0)
                            }
                            "up" => i.saturating_sub(1),
                            "prev" => i.saturating_sub(6),
                            "next" => (i + 6).min(last),
                            _ => (i + 1).min(last),
                        };
                        tab.scroll.scroll_to_item(tab.selected);
                        return;
                    }
                    _ => {}
                }
            }
            if self.typing
                && (!tab.browser
                    || matches!(
                        key,
                        "new" | "login" | "next-tab" | "prev-tab" | "list" | "close"
                    )
                    || key.parse::<usize>().is_ok())
            {
                self.typing = false;
                println!("event {}", json!({"action":"google-compose","value":""}));
            }
            if key == "read" && !tab.browser {
                return;
            }
        }
        match key {
            "new" | "login" => {
                self.serial += 1;
                self.tabs.push(Tab {
                    browser: key == "login",
                    login: key == "login",
                    id: self.serial,
                    origin: String::new(),
                    title: if key == "login" {
                        "Google Account"
                    } else {
                        "New chat"
                    }
                    .into(),
                    ..Default::default()
                });
                self.current = count;
            }
            "close" => {
                let old = self.tabs.remove(self.current);
                self.key(&format!("close:{}", old.id));
                if self.tabs.is_empty() {
                    return self.navigate("new");
                }
                self.current = self.current.min(self.tabs.len() - 1);
            }
            "next-tab" => self.current = (self.current + 1) % count,
            "prev-tab" => self.current = (self.current + count - 1) % count,
            "list" => {
                self.list = !self.list;
                if self.list {
                    self.key("read");
                    self.send(json!({"op":"hide"}));
                }
                self.geometry = None;
                return;
            }
            _ => {
                if let Ok(n) = key.parse::<usize>() {
                    if !(1..=count).contains(&n) {
                        return;
                    }
                    self.current = n - 1;
                } else {
                    return self.key(key);
                }
            }
        }
        self.list = false;
        self.geometry = None;
        let op = if key == "login" { "login" } else { "tab" };
        self.key(&format!("{op}:{}", self.tabs[self.current].id));
    }
    pub fn command(&mut self, cmd: Command, cx: &mut Context<Self>) {
        match cmd {
            Command::Tool(Control::Navigate { key }) => {
                self.navigate(&key);
                cx.notify();
            }
            Command::Tool(Control::Edit { tab, action, text })
                if self.typing
                    && self
                        .tabs
                        .get(self.current)
                        .is_some_and(|t| t.id == tab && !t.browser) =>
            {
                let t = &mut self.tabs[self.current];
                if let Some(cursor) = action
                    .strip_prefix("draft:")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    t.cursor = cursor;
                    t.draft = text;
                } else if action == "send" {
                    t.draft = text;
                    self.navigate("send");
                }
                cx.notify();
            }
            Command::Tool(Control::Edit { tab, action, text })
                if self.typing
                    && self
                        .tabs
                        .get(self.current)
                        .is_some_and(|t| t.id == tab && t.origin == "https://www.google.com") =>
            {
                self.send(json!({"op":"edit","tab":tab,"action":action,"text":text}));
            }
            _ => {}
        }
    }
    fn button(
        label: String,
        key: String,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(SharedString::from(key.clone()))
            .px_2()
            .h(px(28.))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .rounded_md()
            .cursor_pointer()
            .bg(rgb(if selected { 0x204359 } else { PANEL }))
            .text_color(rgb(if selected { ACCENT } else { 0xdfe9fa }))
            .hover(|s| s.bg(rgb(0x30516a)))
            .child(label)
            .on_click(cx.listener(move |app, _, _, cx| {
                app.navigate(&key);
                cx.notify();
            }))
    }
}
impl Drop for Google {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

impl Render for Google {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let w = f32::from(viewport.width);
        let h = f32::from(viewport.height);
        let scale = window.scale_factor();
        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x101a29))
            .text_color(rgb(0xdfe9fa))
            .text_size(px(13.))
            .overflow_hidden();
        if let Some(error) = &self.error {
            return body.child(error.clone());
        }
        let bar = || {
            div()
                .flex()
                .items_center()
                .h(px(36.))
                .px_1()
                .gap_1()
                .flex_shrink_0()
        };
        let mut tabs = bar()
            .child(Self::button("☰".into(), "list".into(), self.list, cx))
            .child(Self::button("+".into(), "new".into(), false, cx))
            .child(Self::button("×".into(), "close".into(), false, cx));
        let visible = (((w - 120.) / 160.) as usize).max(1);
        let start = self.current.saturating_sub(visible - 1);
        let mut list = div().id("google-tabs").flex_1().overflow_y_scroll().p_2();
        for (i, t) in self.tabs.iter().enumerate() {
            let selected = i == self.current;
            if self.list {
                list = list.child(Self::button(
                    format!("{}   {}", i + 1, t.title),
                    format!("{}", i + 1),
                    selected,
                    cx,
                ));
            } else if (start..start + visible).contains(&i) {
                tabs = tabs.child(Self::button(
                    format!(
                        "{}  {}",
                        i + 1,
                        t.title.chars().take(12).collect::<String>()
                    ),
                    format!("{}", i + 1),
                    selected,
                    cx,
                ));
            }
        }
        body = body.child(tabs);
        if self.list {
            return body.child(list);
        }
        let mut tools = bar();
        for (key, label) in [
            ("back", "←"),
            ("forward", "→"),
            ("reload", "↻"),
            ("ask", "Ask  i"),
            ("read", "Read  Esc"),
            ("login", "Sign in"),
        ] {
            tools = tools.child(Self::button(
                label.into(),
                key.into(),
                matches!((key, self.typing), ("ask", true) | ("read", false)),
                cx,
            ));
        }
        let tab = &self.tabs[self.current];
        let browser = tab.browser;
        if !tab.login {
            tools = tools.child(Self::button(
                if browser { "Chat" } else { "Browser" }.into(),
                "browser".into(),
                false,
                cx,
            ));
        }
        tools = tools.child(
            div()
                .text_color(rgb(ACCENT))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(self.tabs[self.current].origin.clone()),
        );
        if browser && w > 870. {
            tools = tools.child(div().ml_3().child("n/p  turns     j/k  blocks     w  copy"));
        }
        if let Ok(parent) = Embed::xid(window) {
            let geo = (
                parent,
                (72. * scale).round() as u16,
                (w * scale).round() as u16,
                ((h - 72.) * scale).max(1.).round() as u16,
            );
            if self.geometry != Some(geo) && geo.2 > 0 {
                self.geometry = Some(geo);
                self.send(json!({"op":"place","parent":parent,"x":if browser {0i16} else {i16::MIN},"y":geo.1,"width":geo.2,"height":geo.3}));
            }
        }
        if !browser {
            let tab = &self.tabs[self.current];
            let mut chat = div()
                .id(("chat", tab.id))
                .track_scroll(&tab.scroll)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4();
            if tab.blocks.is_empty() {
                chat = chat.child(div().text_color(rgb(ACCENT)).child(
                    "Google AI Mode   ·   Press i to ask   ·   Open Browser to check the page",
                ));
            }
            for (i, block) in tab.blocks.iter().enumerate() {
                chat = chat.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(if i == tab.selected { PANEL } else { 0x101a29 }))
                        .text_color(rgb(if block.question { ACCENT } else { 0xdfe9fa }))
                        .child(block.text.clone()),
                );
            }
            let mut draft = tab.draft.clone();
            if self.typing {
                let pos = draft
                    .char_indices()
                    .nth(tab.cursor)
                    .map_or(draft.len(), |(i, _)| i);
                draft.insert(pos, '▏');
            } else if draft.is_empty() {
                draft = "Ask Google AI…   i".into();
            }
            return body
                .child(tools)
                .child(chat)
                .child(
                    div()
                        .px_4()
                        .text_color(rgb(ACCENT))
                        .child(tab.status.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .p_3()
                        .flex_shrink_0()
                        .child(
                            div()
                                .id("composer")
                                .flex_1()
                                .max_h(px(160.))
                                .overflow_y_scroll()
                                .rounded_md()
                                .p_3()
                                .bg(rgb(PANEL))
                                .border_1()
                                .border_color(rgb(if self.typing { ACCENT } else { 0x30516a }))
                                .child(draft)
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.navigate("ask");
                                    cx.notify();
                                })),
                        )
                        .child(Self::button("Send".into(), "send".into(), false, cx)),
                );
        }
        body.child(tools)
            .child(div().p_4().child("Opening Google AI Mode…"))
    }
}

#[cfg(test)]
mod tests {
    use super::Google;

    #[test]
    fn chat_drafts_survive_browser_and_tab_switches() {
        let mut app = Google::empty();
        app.navigate("new");
        app.navigate("ask");
        app.tabs[0].draft = "第一題".into();
        app.tabs[0].cursor = 2;
        app.navigate("browser");
        assert!(!app.typing);
        assert!(app.tabs[0].browser);
        app.navigate("new");
        assert!(!app.tabs[1].browser);
        assert!(app.tabs[1].draft.is_empty());
        app.navigate("prev-tab");
        app.navigate("browser");
        app.navigate("ask");
        assert!(app.typing);
        assert_eq!(app.tabs[app.current].draft, "第一題");
        assert_eq!(app.tabs[app.current].cursor, 2);
    }

    #[test]
    fn tabs_keep_stable_webview_ids() {
        let mut app = Google::empty();
        for action in ["new", "new", "login", "next-tab"] {
            app.navigate(action);
        }
        assert_eq!(app.current, 0);
        app.navigate("prev-tab");
        assert_eq!(app.current, 2);
        app.navigate("list");
        assert!(app.list);
        app.navigate("2");
        assert!(!app.list);
        app.navigate("close");
        assert_eq!(app.tabs[app.current].id, 3);
        app.navigate("9");
        assert_eq!(app.current, 1);
        app.navigate("close");
        app.navigate("close");
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].id, 4);
    }
}
