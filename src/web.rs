use crate::{Command, Embed, HostCommand, input, preview::Action};
use anyhow::{Context, Result};
use gtk::{glib, prelude::*};
use std::{cell::Cell, rc::Rc};
use url::Url;
use webkit2gtk::{LoadEvent, WebContext, WebView, WebViewExt};
use x11rb::protocol::xproto::ConnectionExt;

fn scroll(view: &WebView, ratio: f32) {
    let script = format!(
        "window.scrollTo(0, (document.scrollingElement.scrollHeight-innerHeight)*{})",
        ratio.clamp(0., 1.)
    );
    view.evaluate_javascript(&script, None, None, None::<&gtk::gio::Cancellable>, |_| {});
}

pub(crate) fn init_x11() -> Result<()> {
    // Both embedded WebKit views need an XID for reparenting into Emacs.
    gtk::gdk::set_allowed_backends("x11");
    gtk::init().context("Cannot connect to the Emacs X11 display")
}

pub fn run(base: Url, cache: Option<std::path::PathBuf>) -> Result<()> {
    init_x11()?;
    let host = gtk::Window::new(gtk::WindowType::Popup);
    host.set_accept_focus(false);
    let context = WebContext::new_ephemeral();
    if let Some(root) = cache {
        use webkit2gtk::{URISchemeRequestExt, WebContextExt};
        context.register_uri_scheme("gpui-cache", move |req| {
            let path = req.uri().and_then(|uri| crate::cached_path(&root, &uri));
            if let Some(path) = path
                && let Ok(bytes) = std::fs::read(&path)
            {
                let len = bytes.len() as i64;
                let stream =
                    gtk::gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
                req.finish(&stream, len, mime_guess::from_path(path).first_raw());
            } else {
                req.finish_error(&mut glib::Error::new(
                    gtk::gio::IOErrorEnum::NotFound,
                    "Uncached asset",
                ));
            }
        });
    }
    let web = WebView::with_context(&context);
    web.connect_web_process_terminated(|_, reason| eprintln!("terminated {reason:?}"));
    host.add(&web);
    let mut embed = embed(&host)?;
    println!("ready {}", embed.xid);
    let ratio = Rc::new(Cell::new(0.));
    let pending = ratio.clone();
    web.connect_load_changed(move |view, event| {
        if event == LoadEvent::Finished {
            scroll(view, pending.get());
        }
    });
    let rx = input();
    glib::MainContext::default().block_on(async move {
        while let Ok(cmd) = rx.recv().await {
            match cmd {
                Command::Tool(_) => (),
                Command::Host(HostCommand::Quit) => break,
                Command::Host(cmd) => place(&host, &mut embed, cmd)?,
                Command::Content(Action::Document { text }) => {
                    web.load_html(&text, Some(base.as_str()))
                }
                Command::Content(Action::Scroll { ratio: r }) => {
                    ratio.set(r);
                    scroll(&web, r);
                }
                Command::Content(Action::Copy) => web.execute_editing_command("Copy"),
            }
        }
        Ok(())
    })
}

pub(crate) fn embed(host: &gtk::Window) -> Result<Embed> {
    host.realize();
    let native = host
        .window()
        .context("GTK window missing")?
        .dynamic_cast::<gdkx11::X11Window>()
        .ok()
        .context("X11 required")?;
    // Embedded windows receive no window-manager frame acknowledgements.
    native.set_frame_sync_enabled(false);
    host.display().sync();
    Embed::from_xid(native.xid().try_into()?)
}
pub(crate) fn place(host: &gtk::Window, embed: &mut Embed, command: HostCommand) -> Result<()> {
    let HostCommand::Place {
        parent,
        x,
        y,
        width,
        height,
    } = command
    else {
        return embed.hide();
    };
    host.move_(x.into(), y.into());
    host.resize(width.into(), height.into());
    if embed.parent != Some(parent) {
        embed
            .conn
            .reparent_window(embed.xid, parent, x, y)?
            .check()?;
        embed.parent = Some(parent);
    }
    host.show_all();
    host.display().sync();
    embed.place(parent, x, y, width, height)
}
