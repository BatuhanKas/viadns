#[allow(dead_code)]
#[path = "../../../src/activity.rs"]
mod activity;
#[allow(dead_code)]
#[path = "../../../src/cache.rs"]
mod cache;
#[allow(dead_code)]
#[path = "../../../src/config.rs"]
mod config;
#[allow(dead_code)]
#[path = "../../../src/dpi.rs"]
mod dpi;
#[allow(dead_code)]
#[path = "../../../src/proxy.rs"]
mod proxy;
#[allow(dead_code)]
#[path = "../../../src/server.rs"]
mod server;
#[path = "../../../src/upstream.rs"]
mod upstream;

mod tun;
mod tunnel;

use std::ffi::c_void;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::Mutex;

use tokio::runtime::{Builder, Runtime};

static ENGINE: Mutex<Option<Runtime>> = Mutex::new(None);

/// `Engine.start(int fd)`: takes ownership of the VPN interface descriptor.
///
/// # Safety
/// `fd` must be an open, non-blocking descriptor detached from its Java owner.
#[no_mangle]
pub unsafe extern "C" fn Java_app_viadns_Engine_start(
    _env: *mut c_void,
    _class: *mut c_void,
    fd: i32,
) -> u8 {
    #[cfg(target_os = "android")]
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("viadns")
            .with_max_level(log::LevelFilter::Info),
    );

    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    match start(fd) {
        Ok(runtime) => {
            replace_engine(Some(runtime));
            1
        }
        Err(err) => {
            log::error!("failed to start engine: {err:#}");
            0
        }
    }
}

/// `Engine.stop()`: drops every connection and closes the VPN interface.
#[no_mangle]
pub extern "C" fn Java_app_viadns_Engine_stop(_env: *mut c_void, _class: *mut c_void) {
    replace_engine(None);
}

fn start(fd: OwnedFd) -> anyhow::Result<Runtime> {
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let device = {
        let _guard = runtime.enter();
        tun::TunDevice::new(fd)?
    };
    let tunnel = tunnel::Tunnel::new()?;
    runtime.spawn(async move {
        if let Err(err) = tunnel.run(device).await {
            log::error!("tunnel stopped: {err:#}");
        }
    });
    Ok(runtime)
}

fn replace_engine(next: Option<Runtime>) {
    let mut engine = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(previous) = std::mem::replace(&mut *engine, next) {
        previous.shutdown_background();
    }
}
