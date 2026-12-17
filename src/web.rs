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

pub fn run(base: Url) -> Result<()> {
    gtk::init()?;
    let host = gtk::Window::new(gtk::WindowType::Popup);
    host.set_accept_focus(false);
    let web = WebView::with_context(&WebContext::new_ephemeral());
    web.connect_web_process_terminated(|_, reason| eprintln!("terminated {reason:?}"));
    host.add(&web);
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
    let mut embed = Embed::from_xid(native.xid().try_into()?)?;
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
                Command::Host(HostCommand::Quit) => break,
                Command::Host(HostCommand::Hide) => embed.hide()?,
                Command::Host(HostCommand::Place {
                    parent,
                    x,
                    y,
                    width,
                    height,
                }) => {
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
                    embed.place(parent, x, y, width, height)?;
                }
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
