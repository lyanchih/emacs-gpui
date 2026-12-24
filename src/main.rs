extern crate gpui_kit as gpui;

use anyhow::{Result, bail};
mod apps;
mod google;
mod images;
mod inspect;
mod preview;
mod web;
use gpui::{
    App, AppContext, Bounds, Window, WindowBounds, WindowKind, WindowOptions, point, px, size,
};
use preview::{Format, Preview};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Deserialize;
use std::{
    io::{self, BufRead},
    sync::Arc,
};
use url::Url;
use x11rb::{
    connection::Connection,
    protocol::xproto::{ConfigureWindowAux, ConnectionExt, StackMode},
    rust_connection::RustConnection,
};

#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "lowercase")]
enum HostCommand {
    Place {
        parent: u32,
        x: i16,
        y: i16,
        width: u16,
        height: u16,
    },
    Hide,
    Quit,
}

// The GPUI connection owns the child. This connection only manages geometry.
struct Embed {
    conn: RustConnection,
    xid: u32,
    parent: Option<u32>,
    visible: bool,
}

impl Embed {
    fn xid(window: &Window) -> Result<u32> {
        Ok(match HasWindowHandle::window_handle(window)?.as_raw() {
            RawWindowHandle::Xcb(h) => h.window.get(),
            RawWindowHandle::Xlib(h) => h.window.try_into()?,
            _ => bail!("GPUI must use X11"),
        })
    }
    fn new(window: &Window) -> Result<Self> {
        Self::from_xid(Self::xid(window)?)
    }
    fn from_xid(xid: u32) -> Result<Self> {
        let (conn, _) = x11rb::connect(None)?;
        conn.unmap_window(xid)?.check()?;
        Ok(Self {
            conn,
            xid,
            parent: None,
            visible: false,
        })
    }
    fn place(&mut self, parent: u32, x: i16, y: i16, width: u16, height: u16) -> Result<()> {
        if width == 0 || height == 0 {
            bail!("empty preview area")
        }
        if self.parent != Some(parent) {
            self.hide()?;
            self.conn.reparent_window(self.xid, parent, x, y)?.check()?;
            self.parent = Some(parent);
        }
        self.conn
            .configure_window(
                self.xid,
                &ConfigureWindowAux::new()
                    .x(i32::from(x))
                    .y(i32::from(y))
                    .width(u32::from(width))
                    .height(u32::from(height))
                    .stack_mode(StackMode::ABOVE),
            )?
            .check()?;
        if !self.visible {
            self.conn.map_window(self.xid)?.check()?;
            self.visible = true;
        }
        self.conn.flush()?;
        Ok(())
    }
    fn hide(&mut self) -> Result<()> {
        if self.visible {
            self.conn.unmap_window(self.xid)?.check()?;
            self.visible = false;
        }
        Ok(())
    }
}

#[derive(Deserialize, Debug)]
#[serde(untagged)]
enum Command {
    Host(HostCommand),
    Content(preview::Action),
    Tool(apps::Control),
}

fn input() -> async_channel::Receiver<Command> {
    let (tx, rx) = async_channel::bounded(8);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            match serde_json::from_str(&line) {
                Ok(cmd) => {
                    if tx.send_blocking(cmd).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    eprintln!("Invalid command: {e}");
                    break;
                }
            }
        }
    });
    rx
}

async fn serve<V: gpui::Render>(
    cx: &mut gpui::AsyncApp,
    build: impl FnOnce(&mut gpui::Context<V>) -> V + 'static,
    apply: impl Fn(&mut V, Command, &mut gpui::Context<V>),
) -> Result<()> {
    let rx = input();
    // X11 maps GPUI windows during creation. Create an unmanaged popup
    // offscreen so the WM never decorates it or takes focus from Emacs.
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        focus: false,
        show: false,
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(-2048.), px(-2048.)),
            size(px(128.), px(128.)),
        ))),
        ..Default::default()
    };
    let (handle, view) = cx
        .update(|app| gpui::open_window(options, app, move |_, cx| cx.new(build)))
        .await?;
    let mut embed = handle.update(cx, |_, window, _| Embed::new(window))??;
    println!("ready {}", embed.xid);
    while let Ok(cmd) = rx.recv().await {
        match cmd {
            Command::Host(HostCommand::Quit) => break,
            Command::Host(HostCommand::Hide) => embed.hide()?,
            Command::Host(HostCommand::Place {
                parent,
                x,
                y,
                width,
                height,
            }) => {
                embed.place(parent, x, y, width, height)?;
                handle.update(cx, |_, window, _| window.refresh())?;
            }
            other => cx.update(|cx| view.update(cx, |view, cx| apply(view, other, cx))),
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let root = std::env::current_dir()?;
    let mut base = Url::from_directory_path(&root)
        .map_err(|_| anyhow::anyhow!("invalid working directory"))?;
    let name = std::env::args()
        .find_map(|arg| arg.strip_prefix("--format=").map(str::to_owned))
        .unwrap_or_else(|| "markdown".into());
    if name == "google-web" {
        return google::browser::run();
    }
    let google = name == "google";
    let isolated = name.starts_with("tramp-");
    if isolated {
        base = Url::parse("gpui-cache://document/")?;
    }
    let tool = apps::Options::parse(&name)?;
    let inspector = inspect::Options::parse(&name);
    if !google
        && inspector.is_none()
        && tool.is_none()
        && matches!(
            Format::parse(name.strip_prefix("tramp-").unwrap_or(&name))?,
            Format::Html
        )
    {
        return web::run(base, isolated.then_some(root));
    }
    let remote = std::env::args().any(|a| a == "--remote-images");
    gpui::application()
        .with_assets(gpui::assets::Assets)
        .run(move |cx: &mut App| {
            gpui::init(cx);
            if remote {
                cx.set_http_client(Arc::new(images::Client::new()));
            }
            cx.spawn(async move |cx| {
                let result = if google {
                    serve(cx, google::Google::new, google::Google::command).await
                } else if let Some(options) = inspector {
                    serve(
                        cx,
                        move |cx| inspect::Inspector::new(options, cx),
                        inspect::Inspector::command,
                    )
                    .await
                } else if let Some(options) = tool {
                    serve(
                        cx,
                        move |cx| apps::Tool::new(options, cx),
                        |view, cmd, cx| {
                            if let Command::Tool(control) = cmd {
                                view.control(control, cx)
                            }
                        },
                    )
                    .await
                } else {
                    serve(
                        cx,
                        move |cx| Preview::new(base, cx),
                        |view, cmd, cx| {
                            if let Command::Content(action) = cmd {
                                view.apply(action, cx)
                            }
                        },
                    )
                    .await
                };
                if let Err(err) = result {
                    eprintln!("Preview failed: {err:#}");
                    std::process::exit(1);
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}

// Remote documents only resolve files inside their private session cache.
fn cached_path(root: &std::path::Path, uri: &str) -> Option<std::path::PathBuf> {
    let url = Url::parse("gpui-cache://document/").ok()?.join(uri).ok()?;
    if url.scheme() != "gpui-cache" || url.host_str() != Some("document") {
        return None;
    }
    let mut local = Url::parse("file:///").ok()?;
    local.set_path(url.path());
    let path = local.to_file_path().ok()?;
    let root = root.canonicalize().ok()?;
    let path = root
        .join(path.strip_prefix("/").ok()?)
        .canonicalize()
        .ok()?;
    (path.starts_with(root) && path.is_file()).then_some(path)
}
