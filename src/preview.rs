use gpui::component::{
    ActiveTheme,
    text::{TextView, TextViewState},
};
use gpui::{
    AppContext, Context, Entity, ImageSource, IntoElement, ParentElement, Render, Styled, Window,
    div,
};
use url::Url;

pub enum Format {
    Markdown,
    Html,
}

impl Format {
    pub fn parse(name: &str) -> anyhow::Result<Self> {
        match name {
            "markdown" => Ok(Self::Markdown),
            "html" => Ok(Self::Html),
            _ => anyhow::bail!("Unknown preview format: {name}"),
        }
    }
}

impl Preview {
    pub fn new(base: Url, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| TextViewState::markdown("", cx));
        Self { state, base }
    }
}

pub struct Preview {
    state: Entity<TextViewState>,
    base: Url,
}

fn image_source(base: &Url, uri: &gpui::SharedUri) -> ImageSource {
    if base.scheme() == "gpui-cache" && !uri.starts_with("https://") && !uri.starts_with("http://")
    {
        return crate::cached_path(std::path::Path::new("."), uri.as_str())
            .unwrap_or_else(|| std::path::PathBuf::from(".missing"))
            .into();
    }
    if let Ok(url) = base.join(uri.as_str())
        && let Ok(path) = url.to_file_path()
        && path.is_file()
    {
        return path.into();
    }
    uri.clone().into()
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = self.base.clone();
        div()
            .size_full()
            .p_4()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                TextView::new(&self.state)
                    .scrollable(true)
                    .selectable(true)
                    .image_source(move |uri| image_source(&base, uri))
                    .on_link_click(|url, _, _, cx| {
                        if url.starts_with("https://") || url.starts_with("http://") {
                            cx.open_url(url)
                        }
                    }),
            )
    }
}

use gpui::{point, px};
use serde::Deserialize;

#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Action {
    Document { text: String },
    Scroll { ratio: f32 },
    Copy,
}

impl Preview {
    pub fn apply(&self, action: Action, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| match action {
            Action::Document { text } => state.set_text(&text, cx),
            Action::Scroll { ratio } => {
                let list = state.list_state();
                let max = list.max_offset_for_scrollbar().y;
                list.set_offset_from_scrollbar(point(px(0.), -max * ratio.clamp(0., 1.)));
                cx.notify();
            }
            Action::Copy => {
                let text = state.selected_text();
                if !text.is_empty() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }
        })
    }
}
