//! The GTK process shares one private, persistent WebKit context across tabs.
use crate::{Command, HostCommand, apps::Control, input, web};
use anyhow::{Context, Result};
use gtk::{
    gdk::{ModifierType, keys::constants as keys},
    glib,
    prelude::*,
};
use javascriptcore::ValueExt as JsValueExt;
use serde_json::json;
use std::{cell::Cell, os::unix::fs::DirBuilderExt, rc::Rc};
use webkit2gtk::{
    CookieManagerExt, CookiePersistentStorage, LoadEvent, WebContext, WebContextExt, WebView,
    WebViewExt, WebsiteDataManager,
};
use x11rb::{
    CURRENT_TIME,
    connection::Connection,
    protocol::xproto::{ConnectionExt, InputFocus},
    rust_connection::RustConnection,
};

struct Focus {
    conn: RustConnection,
    xid: u32,
    previous: Cell<Option<u32>>,
}
impl Focus {
    fn set(&self, typing: bool) -> Result<()> {
        let current = self.conn.get_input_focus()?.reply()?.focus;
        let target = if typing {
            if current == self.xid && self.previous.get().is_some() {
                return Ok(());
            }
            // A focus-on-click window manager may have already focused the
            // popup. Keep the mode and the X11 focus in sync in that case.
            let previous = if current == self.xid {
                let parent = self.conn.query_tree(self.xid)?.reply()?.parent;
                self.conn.query_tree(parent)?.reply()?.parent
            } else {
                current
            };
            self.previous.set(Some(previous));
            self.xid
        } else {
            let Some(old) = self.previous.take() else {
                return Ok(());
            };
            if current != self.xid {
                println!("{}", json!({"typing":false}));
                return Ok(());
            }
            old
        };
        self.conn
            .set_input_focus(InputFocus::PARENT, target, CURRENT_TIME)?
            .check()?;
        self.conn.flush()?;
        println!("{}", json!({"typing":typing}));
        Ok(())
    }
}

fn context() -> Result<WebContext> {
    let root = glib::user_data_dir().join("emacs-gpui/google");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)?;
    let data = WebsiteDataManager::builder()
        .base_data_directory(root.to_string_lossy().as_ref())
        .base_cache_directory(
            glib::user_cache_dir()
                .join("emacs-gpui/google")
                .to_string_lossy()
                .as_ref(),
        )
        .build();
    let ctx = WebContext::with_website_data_manager(&data);
    ctx.cookie_manager()
        .context("Missing cookie manager")?
        .set_persistent_storage(
            &root.join("cookies.sqlite").to_string_lossy(),
            CookiePersistentStorage::Sqlite,
        );
    Ok(ctx)
}

fn style_conversation(view: &WebView) {
    use webkit2gtk::{
        UserContentInjectedFrames, UserContentManagerExt, UserStyleLevel, UserStyleSheet,
    };
    // Compositing a WebKit surface inside the GPUI X11 child can stall caret
    // and text updates, especially under XWayland. Keep this per chat view.
    if let Some(settings) = WebViewExt::settings(view) {
        use webkit2gtk::{HardwareAccelerationPolicy, SettingsExt};
        settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
    }
    if let Some(manager) = view.user_content_manager() {
        manager.add_style_sheet(&UserStyleSheet::new(
            include_str!("conversation.css"),
            UserContentInjectedFrames::TopFrame,
            UserStyleLevel::User,
            &[
                "https://www.google.com/search*",
                "https://www.google.com/ai*",
            ],
            &[],
        ));
    }
}

fn page(ctx: &WebContext, id: usize, login: bool, focus: Rc<Focus>) -> WebView {
    let view = WebView::with_context(ctx);
    if !login {
        style_conversation(&view);
    }
    if !login {
        let weak = view.downgrade();
        glib::spawn_future_local(async move {
            let mut last = String::new();
            loop {
                glib::timeout_future(std::time::Duration::from_millis(350)).await;
                let Some(view) = weak.upgrade() else { break };
                if view.is_loading() {
                    continue;
                }
                if let Ok(value) = view
                    .evaluate_javascript_future(
                        concat!("(", include_str!("chat.js"), ")(null)"),
                        None,
                        None,
                    )
                    .await
                {
                    let raw = value.to_str().to_string();
                    if !raw.is_empty()
                        && raw != last
                        && let Ok(event) = serde_json::from_str::<serde_json::Value>(&raw)
                    {
                        println!("{}", json!({"id":id,"blocks":event["blocks"]}));
                        last = raw;
                    }
                }
            }
        });
    }
    let mouse_focus = focus.clone();
    view.connect_button_press_event(move |v, _| {
        v.grab_focus();
        if let Err(e) = mouse_focus.set(true) {
            eprintln!("{e}");
        }
        glib::Propagation::Proceed
    });
    view.connect_uri_notify(move |v| {
        let origin = v
            .uri()
            .and_then(|uri| url::Url::parse(&uri).ok())
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default();
        println!("{}", json!({"id":id,"origin":origin}));
    });
    view.connect_title_notify(move |v| {
        println!(
            "{}",
            json!({"id":id,"title":v.title().unwrap_or_default().as_str()})
        );
    });
    view.connect_load_changed(move |v, event| {
        if event == LoadEvent::Finished {
            println!("{}", json!({"loaded":true,"id":id}));
            if !login && v.has_focus() {
                run_script(v, "focus");
            }
        }
    });
    view.load_uri(if login {
        "https://accounts.google.com/"
    } else {
        "https://www.google.com/ai"
    });
    view
}

fn run_script(view: &WebView, key: impl Into<serde_json::Value>) {
    let key = key.into();
    let script = format!("({})({})", include_str!("navigation.js"), key);
    let copy = key == "copy";
    let v = view.clone();
    view.evaluate_javascript(
        &script,
        None,
        None,
        None::<&gtk::gio::Cancellable>,
        move |result| {
            if let Err(e) = result {
                eprintln!("Google navigation: {e}");
            } else if copy {
                v.execute_editing_command("Copy");
            }
        },
    );
}

fn ask(view: &WebView, focus: &Focus) -> Result<()> {
    view.grab_focus();
    focus.set(true)?;
    run_script(view, "focus");
    Ok(())
}

pub fn run() -> Result<()> {
    web::init_x11()?;
    let host = gtk::Window::new(gtk::WindowType::Popup);
    let stack = gtk::Stack::new();
    stack.set_homogeneous(false);
    host.add(&stack);
    let mut embed = web::embed(&host)?;
    let focus = Rc::new(Focus {
        conn: x11rb::connect(None)?.0,
        xid: embed.xid,
        previous: Cell::new(None),
    });
    let keys_focus = focus.clone();
    let keys_stack = stack.clone();
    // X11 routes keys to the child under the pointer even with Emacs focused.
    // Resolve reading shortcuts through the same Emacs keymap in that case.
    let prefix = Cell::new(false);
    host.connect_key_press_event(move |_, event| {
        let key = event.keyval();
        let ctrl = event.state().contains(ModifierType::CONTROL_MASK);
        let alt = event.state().contains(ModifierType::MOD1_MASK);
        if keys_focus.previous.get().is_none() {
            if event.is_modifier() {
                return glib::Propagation::Stop;
            }
            if ctrl && key == keys::c {
                prefix.set(true);
                return glib::Propagation::Stop;
            }
            // Do not send the mode transition through two IPC hops. The next
            // key may already be queued and must go straight to WebKit.
            if !prefix.get()
                && !ctrl
                && !alt
                && matches!(key, keys::i | keys::Return)
                && let Some(view) = keys_stack
                    .visible_child()
                    .and_then(|w| w.downcast::<WebView>().ok())
            {
                if let Err(e) = ask(&view, &keys_focus) {
                    eprintln!("{e}");
                }
                return glib::Propagation::Stop;
            }
            let name = match key {
                keys::Tab => "TAB".into(),
                keys::ISO_Left_Tab => "<backtab>".into(),
                keys::Return => "RET".into(),
                keys::Up => "<up>".into(),
                keys::Down => "<down>".into(),
                keys::Page_Up => "<prior>".into(),
                keys::Page_Down => "<next>".into(),
                keys::Home => "<home>".into(),
                keys::End => "<end>".into(),
                keys::Left => "<left>".into(),
                keys::Right => "<right>".into(),
                _ => key
                    .to_unicode()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|c| c.to_string())
                    .unwrap_or_default(),
            };
            let modifier = if prefix.replace(false) {
                "C-c "
            } else if alt {
                "M-"
            } else if ctrl {
                "C-"
            } else {
                ""
            };
            if !name.is_empty() {
                println!("{}", json!({"shortcut":format!("{modifier}{name}")}));
            }
            return glib::Propagation::Stop;
        }
        let action = if key == keys::Escape || ctrl && key == keys::g {
            "read".to_owned()
        } else if ctrl && key == keys::Tab {
            "next-tab".to_owned()
        } else if ctrl && key == keys::ISO_Left_Tab {
            "prev-tab".to_owned()
        } else if alt && let Some(n @ '1'..='9') = key.to_unicode() {
            n.to_string()
        } else {
            return glib::Propagation::Proceed;
        };
        let _ = keys_focus.set(false);
        println!("{}", json!({"key":action}));
        glib::Propagation::Stop
    });
    let ctx = context()?;
    let rx = input();
    glib::MainContext::default().block_on(async move {
        while let Ok(cmd) = rx.recv().await {
            match cmd {
                Command::Host(HostCommand::Quit) => break,
                Command::Host(cmd) => {
                    web::place(&host, &mut embed, cmd)?;
                }
                Command::Tool(Control::Edit { tab, action, text }) => {
                    if action == "send-prompt" {
                        if let Some(view) = stack
                            .child_by_name(&tab.to_string())
                            .and_then(|w| w.downcast::<WebView>().ok())
                        {
                            let script =
                                format!("return ({})({})", include_str!("chat.js"), json!(text));
                            view.call_async_javascript_function(
                                &script,
                                None,
                                None,
                                None,
                                None::<&gtk::gio::Cancellable>,
                                move |result| {
                                    let status = result
                                        .ok()
                                        .and_then(|v| {
                                            serde_json::from_str::<serde_json::Value>(&v.to_str())
                                                .ok()
                                        })
                                        .unwrap_or_else(
                                            || json!({"error":"Check Browser before retrying."}),
                                        );
                                    println!("{}", json!({"id":tab,"submission":status}));
                                },
                            );
                        }
                    } else if focus.previous.get().is_some()
                        && stack.visible_child_name().as_deref() == Some(tab.to_string().as_str())
                        && let Some(view) = stack
                            .visible_child()
                            .and_then(|w| w.downcast::<WebView>().ok())
                    {
                        run_script(&view, json!({"action":action,"text":text}));
                    }
                }
                Command::Tool(Control::Navigate { key }) => {
                    if let Some((op, id)) = key.split_once(':') {
                        focus.set(false)?;
                        if op == "close" {
                            if let Some(child) = stack.child_by_name(id) {
                                stack.remove(&child);
                            }
                        } else {
                            if stack.child_by_name(id).is_none() {
                                let v = page(&ctx, id.parse()?, op == "login", focus.clone());
                                stack.add_named(&v, id);
                                v.show();
                            }
                            stack.set_visible_child_name(id);
                        }
                        continue;
                    }
                    let Some(view) = stack
                        .visible_child()
                        .and_then(|v| v.downcast::<WebView>().ok())
                    else {
                        continue;
                    };
                    match key.as_str() {
                        "ask" => ask(&view, &focus)?,
                        "read" => {
                            focus.set(false)?;
                            run_script(&view, "read");
                        }
                        "reload" => view.reload(),
                        "back" => view.go_back(),
                        "forward" => view.go_forward(),
                        _ => run_script(&view, key.as_str()),
                    }
                }
                _ => {}
            }
        }
        let _ = focus.set(false);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires X11 and WebKitGTK"]
    fn read_local_conversation() {
        web::init_x11().unwrap();
        let web = WebView::with_context(&WebContext::new_ephemeral());
        style_conversation(&web);
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.add(&web);
        window.show_all();
        let (tx, rx) = async_channel::bounded(1);
        web.connect_load_changed(move |_, event| {
            if event == LoadEvent::Finished {
                let _ = tx.try_send(());
            }
        });
        web.load_html(
            r#"<header class="RHL8Vb">Logo</header>
            <div id="cnt"><div class="DZ13He" role="navigation">Navigation</div>
            <div class="qEn1od">Sidebar</div>
            <main class="I6JwNc" role="main" style="position:fixed;inset:88px 0 0 64px">
            <section data-turn-id="a"><h2>First</h2><p>One</p><p>Two</p></section>
            <section data-turn-id="b"><h2>Second</h2><p>Three</p></section>
            <span class="CEpIFc">Animated caret</span>
            <div class="wYOqBc"><div class="UEnp2c">Border</div></div>
            <button aria-label="Send" onclick="this.dataset.clicked='yes'">Send</button>
            <textarea id="prompt" style="caret-color:transparent;transition:margin 1s"></textarea><textarea style="width:0;height:0;padding:0;border:0"></textarea>
            </main></div>"#,
            Some("https://www.google.com/search?udm=50"),
        );
        glib::MainContext::default().block_on(async {
            rx.recv().await.unwrap();
            let submit = format!(r#"const button=document.querySelector('button');
                button.disabled=true;
                setTimeout(()=>button.disabled=false,100);
                return ({})("問題");"#, include_str!("chat.js"));
            let status = web.call_async_javascript_function_future(&submit,None,None,None).await.unwrap();
            assert_eq!(status.to_str().as_str(), r#"{"sent":true}"#);
            let js = format!(
                r#"
                const chat=({});
                const before=JSON.parse(chat(null));
                if(!before.blocks.some(b=>b.text==="Three")) throw Error("snapshot");
                if(chat(null)!=="") throw Error("duplicate snapshot");
                if(!document.querySelector("button").dataset.clicked || document.querySelector('#prompt').value!=="問題")
                    throw Error("whole prompt");
                document.querySelector("button").removeAttribute("data-clicked");
                document.querySelector('#prompt').value="";
                document.querySelector("p").textContent="Streaming";
                const go=({});
                const current=()=>document.querySelector('[data-gpui-current]')?.textContent;
                for (const el of document.querySelectorAll('header,.DZ13He,.qEn1od,.CEpIFc,.wYOqBc')) {{
                    if(el.getClientRects().length) throw Error('visible navigation');
                }}
                const panel=document.querySelector('main').getBoundingClientRect();
                if(panel.x || panel.y) throw Error('unused margins');
                go('focus');
                if(document.activeElement.id!=='prompt') throw Error('focus');
                const editor=getComputedStyle(document.activeElement);
                if(editor.caretColor!==editor.color || editor.transitionProperty!=='none')
                    throw Error('editor still uses animated styling');
                go({{action:'insert',text:'中文q'}});
                go({{action:'backspace'}});
                if(document.getElementById('prompt').value!=='中文') throw Error('edit');
                go({{action:'submit'}});
                if(!document.querySelector('button').dataset.clicked) throw Error('local submit');
                go('read');
                go('home');
                go('down');
                go('down');
                go('down');
                if(current()!=='Two') throw Error('moved past turn');
                go('next-turn');
                if(current()!=='Second') throw Error('next turn');
                go('down');
                go('copy');
                if(getSelection().toString()!=='Three') throw Error('copy');
                go('prev-turn');
                if(current()!=='First') throw Error('previous turn');
                true;
            "#,
                include_str!("chat.js"), include_str!("navigation.js")
            );
            web.evaluate_javascript_future(&js, None, None)
                .await
                .unwrap();
            let snapshot = format!("({})(null)", include_str!("chat.js"));
            let result = web.evaluate_javascript_future(&snapshot, None, None).await.unwrap();
            assert!(result.to_str().contains("Streaming"));
        });
        window.close();
    }
}
