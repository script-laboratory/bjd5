use super::*;
use native_windows_gui as nwg;
use std::{cell::RefCell, process::Command};

pub fn run() -> Result<()> {
    nwg::init()?;
    nwg::Font::set_global_family("Yu Gothic UI")?;
    let mut window = nwg::Window::default();
    let mut status = nwg::TextBox::default();
    let mut toggle = nwg::Button::default();
    let mut edit = nwg::Button::default();
    nwg::Window::builder()
        .title("BlackJumboDog")
        .size((530, 370))
        .center(true)
        .flags(
            nwg::WindowFlags::WINDOW | nwg::WindowFlags::VISIBLE | nwg::WindowFlags::MINIMIZE_BOX,
        )
        .build(&mut window)?;
    nwg::TextBox::builder()
        .parent(&window)
        .position((16, 16))
        .size((498, 282))
        .readonly(true)
        .build(&mut status)?;
    nwg::Button::builder()
        .parent(&window)
        .position((16, 314))
        .size((240, 40))
        .text("開始")
        .build(&mut toggle)?;
    nwg::Button::builder()
        .parent(&window)
        .position((274, 314))
        .size((240, 40))
        .text("設定をメモ帳で開く")
        .build(&mut edit)?;
    let running = RefCell::new(None);
    let button = toggle.handle;
    let switch = move || {
        let mut active = running.borrow_mut();
        if active.take().is_some() {
            status.set_text("停止中");
            toggle.set_text("開始");
        } else {
            match start() {
                Ok((runtime, list)) => {
                    *active = Some(runtime);
                    status.set_text(&format!("稼働中\r\n\r\n{list}"));
                    toggle.set_text("停止");
                }
                Err(e) => status.set_text_unix2dos(&format!("起動できませんでした\n{e:#}")),
            }
        }
    };
    switch();
    let handler =
        nwg::full_bind_event_handler(&window.handle, move |event, _, handle| match event {
            nwg::Event::OnWindowClose => nwg::stop_thread_dispatch(),
            nwg::Event::OnButtonClick if handle == button => switch(),
            nwg::Event::OnButtonClick if handle == edit.handle => {
                if let Err(e) = Command::new("notepad.exe").arg("bjd.toml").spawn() {
                    nwg::simple_message("BlackJumboDog", &e.to_string());
                }
            }
            _ => {}
        });
    nwg::dispatch_thread_events();
    nwg::unbind_event_handler(&handler);
    Ok(())
}
