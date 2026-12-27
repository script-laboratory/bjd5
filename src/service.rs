use super::*;
use std::{ffi::OsString, sync::mpsc};
use windows_service::{
    define_windows_service,
    service::*,
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};

const NAME: &str = "BlackJumboDog";
define_windows_service!(entry, run);
pub fn dispatch() -> Result<()> {
    service_dispatcher::start(NAME, entry)?;
    Ok(())
}
fn run(_: Vec<OsString>) {
    if let Err(e) = manage() {
        eprintln!("{e:#}");
    }
}
fn manage() -> Result<()> {
    let (send, receive) = mpsc::channel();
    let handle = service_control_handler::register(NAME, move |event| {
        match event {
            ServiceControl::Interrogate => (),
            ServiceControl::Stop | ServiceControl::Pause | ServiceControl::Continue => {
                let _ = send.send(event);
            }
            _ => return ServiceControlHandlerResult::NotImplemented,
        }
        ServiceControlHandlerResult::NoError
    })?;
    let report = |state, code| {
        handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: if state == ServiceState::Stopped {
                ServiceControlAccept::empty()
            } else {
                ServiceControlAccept::STOP | ServiceControlAccept::PAUSE_CONTINUE
            },
            exit_code: ServiceExitCode::Win32(code),
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        })
    };
    let mut runtime = None;
    let mut event = ServiceControl::Continue;
    loop {
        match event {
            ServiceControl::Continue if runtime.is_none() => match start() {
                Ok((rt, _)) => {
                    runtime = Some(rt);
                    report(ServiceState::Running, 0)?;
                }
                Err(e) => {
                    report(ServiceState::Stopped, 1066)?;
                    return Err(e);
                }
            },
            ServiceControl::Pause => {
                runtime.take();
                report(ServiceState::Paused, 0)?;
            }
            ServiceControl::Stop => break,
            _ => (),
        }
        event = receive.recv()?;
    }
    drop(runtime);
    report(ServiceState::Stopped, 0)?;
    Ok(())
}
