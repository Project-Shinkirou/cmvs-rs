//! C ABI adapter. VM, rendering, audio and save semantics remain in cmvs-rs.
use shinki_emu_abi as abi;
use shinki_emu_sdk::{
    native::{NativeFailure as Failure, ServiceContext},
    runtime::RuntimeEvent,
};
use std::{
    ffi::c_void,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    },
    thread::JoinHandle,
    time::Duration,
};
mod config;
mod font;
mod platform;
mod session;
#[cfg(test)]
mod tests;

fn invalid(status: abi::Status) -> Failure {
    Failure::new(status, "CMVS_RS_ABI", "invalid ABI request or state")
}
fn failed(message: impl Into<String>) -> Failure {
    Failure::new(abi::CORE_ERROR, "CMVS_RS_RUNTIME", message.into())
}
fn boundary(error: *mut abi::Error, run: impl FnOnce() -> Result<(), Failure>) -> abi::Status {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| {
        Err(Failure::new(
            abi::PANICKED,
            "CMVS_RS_PANIC",
            "native entry panicked",
        ))
    }) {
        Ok(()) => {
            if !error.is_null() {
                unsafe { error.write(abi::Error::default()) };
            }
            abi::OK
        }
        Err(cause) => {
            if !error.is_null() {
                unsafe { error.write(cause.diagnostic()) };
            }
            cause.status
        }
    }
}
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static API: abi::CoreApi = abi::CoreApi {
    header: abi::Header::of::<abi::CoreApi>(),
    layout: shinki_emu_abi::CORE_LAYOUT,
    describe: Some(describe),
    open: Some(open),
    input: Some(input),
    state: Some(state),
    cancel: Some(cancel),
    close: Some(close),
    extension: Some(extension),
};
/// Dynamic builds export this symbol; static hosts use its Rust path.
/// # Safety
/// `output` must be null or writable for one pointer.
#[cfg_attr(feature = "dynamic-plugin-export", unsafe(no_mangle))]
pub unsafe extern "C" fn shinki_emu_query(
    version: u32,
    output: *mut *const abi::CoreApi,
) -> abi::Status {
    if output.is_null() {
        return abi::INVALID_ARGUMENT;
    }
    unsafe { output.write(std::ptr::null()) };
    if version != abi::ABI_VERSION {
        return abi::UNSUPPORTED;
    }
    unsafe { output.write(&API) };
    abi::OK
}
pub const QUERY: abi::Query = shinki_emu_query;
fn initialized() -> Result<(), Failure> {
    if INITIALIZED.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(invalid(abi::INVALID_STATE))
    }
}
unsafe extern "C" fn initialize(
    diagnostics: *const abi::Diagnostics,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        let diagnostics =
            unsafe { diagnostics.as_ref() }.ok_or_else(|| invalid(abi::INVALID_ARGUMENT))?;
        if !diagnostics.header.accepts::<abi::Diagnostics>() || diagnostics.emit.is_none() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        unsafe { abi::diagnostic_bridge::install(*diagnostics) }.map_err(invalid)?;
        INITIALIZED.store(true, Ordering::Release);
        Ok(())
    })
}
unsafe extern "C" fn describe(output: *mut abi::Descriptor, error: *mut abi::Error) -> abi::Status {
    boundary(error, || {
        initialized()?;
        if output.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        unsafe { output.write(config::descriptor()) };
        Ok(())
    })
}
static PROBE_GAME: Mutex<String> = Mutex::new(String::new());
// Engine startup conventions, not a title/hash list. Profile selection remains upstream.
fn matches_engine(root: &Path) -> Result<bool, Failure> {
    use std::io::Read;
    for name in ["data/pack/start.ps3", "data/pack/start.ps2"] {
        let mut file = match std::fs::File::open(root.join(name)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(failed(e.to_string())),
        };
        let mut signature = [0; 4];
        if file.read_exact(&mut signature).is_ok() && &signature == b"PS2A" {
            return Ok(true);
        }
    }
    Ok(false)
}
unsafe extern "C" fn probe(
    path: abi::Bytes,
    output: *mut abi::ProbeResult,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        initialized()?;
        if output.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        let path = unsafe { path.text(32768) }.map_err(invalid)?;
        let root = Path::new(path);
        if !matches_engine(root)? {
            return Err(invalid(abi::NO_MATCH));
        }
        let mut name = PROBE_GAME.lock().map_err(|_| invalid(abi::PANICKED))?;
        // Path-derived identity, without exposing the host path in metadata.
        *name =
            cmvs_core::format::digest::to_hex(&cmvs_core::format::digest::sha256(path.as_bytes()));
        unsafe {
            output.write(abi::ProbeResult {
                game_id: abi::Bytes::new(name.as_bytes()),
                format: abi::Bytes::new(b"cmvs.ps2a"),
                confidence_permyriad: 9500,
                reserved: 0,
            })
        };
        Ok(())
    })
}
struct Published {
    image: Option<Arc<cmvs_core::render::raster::RgbaImage>>,
    generation: u64,
    timestamp_ns: u64,
}
struct Shared {
    services: Arc<ServiceContext>,
    info: abi::SurfaceInfo,
    canvas: shinki_emu_sdk::StageCanvas,
    frame: Mutex<Published>,
    state: Mutex<abi::SessionState>,
    leases: Arc<AtomicUsize>,
}
enum Command {
    Input(Vec<RuntimeEvent>),
}
struct Handle {
    shared: Arc<Shared>,
    commands: SyncSender<Command>,
    worker: Option<JoinHandle<Result<(), Failure>>>,
}
impl Drop for Handle {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.shared.services.cancel();
            let _ = worker.join();
        }
    }
}
unsafe fn handle<'a>(session: abi::Session) -> Result<&'a Handle, Failure> {
    unsafe { session.cast::<Handle>().as_ref() }.ok_or_else(|| invalid(abi::INVALID_ARGUMENT))
}
unsafe extern "C" fn open(
    request: *const abi::OpenRequest,
    output: *mut abi::OpenResult,
    error: *mut abi::Error,
) -> abi::Status {
    if !output.is_null() {
        unsafe { (*output).session = std::ptr::null_mut() };
    }
    boundary(error, || {
        initialized()?;
        let request = unsafe { request.as_ref() }.ok_or_else(|| invalid(abi::INVALID_ARGUMENT))?;
        if output.is_null()
            || !request.header.accepts::<abi::OpenRequest>()
            || !request.host.header.accepts::<abi::HostServices>()
            || request.session_epoch == 0
            || request.window.focused > 1
            || request.window.suspended > 1
            || request.host.cancellation.is_cancelled.is_none()
            || (request.host.window.request.is_some() && request.host.window.invalidate.is_none())
        {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        abi::RenderExtentSupport::default()
            .validate_request(false, request.render_extent)
            .map_err(invalid)?;
        let settings = config::Settings::parse(
            unsafe { shinki_emu_sdk::native::config_entries(config::descriptor(), request) }
                .map_err(invalid)?,
        )?;
        let path = unsafe { request.game_path.text(32768) }
            .map_err(invalid)?
            .to_owned();
        if !matches_engine(Path::new(&path))? {
            return Err(invalid(abi::NO_MATCH));
        }
        let services = Arc::new(ServiceContext {
            session: request.session_epoch,
            epoch: AtomicU64::new(1),
            cancelled: AtomicBool::new(false),
            waiting: AtomicBool::new(false),
            text: None,
            window: request.host.window.request.map(|_| request.host.window),
            host_cancel: Some(request.host.cancellation),
        });
        if services.is_cancelled() {
            return Err(invalid(abi::CANCELLED));
        }
        let (commands, receiver) = sync_channel(64);
        let (ready, ready_rx) = sync_channel(1);
        let worker_services = services.clone();
        let window = request.window;
        let worker = std::thread::Builder::new()
            .name("cmvs-rs".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    session::run(
                        &path,
                        settings,
                        window,
                        worker_services.clone(),
                        receiver,
                        &ready,
                    )
                }))
                .unwrap_or_else(|_| {
                    Err(Failure::new(
                        abi::PANICKED,
                        "CMVS_RS_WORKER_PANIC",
                        "upstream session panicked",
                    ))
                });
                if let Err(cause) = &result {
                    let _ = ready.try_send(Err(cause.clone()));
                }
                worker_services.invalidate();
                result
            })
            .map_err(|e| failed(e.to_string()))?;
        let shared = loop {
            if services.is_cancelled() {
                services.cancel();
                let _ = worker.join();
                return Err(invalid(abi::CANCELLED));
            }
            match ready_rx.recv_timeout(Duration::from_millis(10)) {
                Ok(Ok(shared)) => break shared,
                Ok(Err(cause)) => {
                    let _ = worker.join();
                    return Err(cause);
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(match worker.join() {
                        Ok(Err(e)) => e,
                        _ => failed("worker exited before ready"),
                    });
                }
            }
        };
        let owned = Box::new(Handle {
            shared,
            commands,
            worker: Some(worker),
        });
        if services.is_cancelled() {
            return Err(invalid(abi::CANCELLED));
        }
        unsafe {
            output.write(abi::OpenResult {
                surface: owned.shared.info,
                session: Box::into_raw(owned).cast(),
                context_epoch: 1,
                output_epoch: 1,
            })
        };
        Ok(())
    })
}
unsafe extern "C" fn input(
    session: abi::Session,
    events: *const abi::InputEvent,
    count: usize,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        let handle = unsafe { handle(session) }?;
        if handle.shared.services.is_cancelled() {
            return Err(invalid(abi::CANCELLED));
        }
        let events = unsafe { abi::borrowed_array(events, count, 256) }.map_err(invalid)?;
        let events = unsafe {
            shinki_emu_sdk::native_input::translate(
                &handle.shared.services,
                &handle.shared.canvas,
                events,
            )
        }
        .map_err(invalid)?;
        handle
            .commands
            .try_send(Command::Input(events))
            .map_err(|_| invalid(abi::CAPACITY))
    })
}
unsafe extern "C" fn control(
    session: abi::Session,
    _command: u32,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        unsafe { handle(session) }?;
        Err(invalid(abi::UNSUPPORTED))
    })
}
unsafe extern "C" fn state(
    session: abi::Session,
    output: *mut abi::SessionState,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        if output.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        let handle = unsafe { handle(session) }?;
        let mut state = *handle
            .shared
            .state
            .lock()
            .map_err(|_| invalid(abi::PANICKED))?;
        state.context_epoch = handle.shared.services.epoch.load(Ordering::Acquire);
        if state.state != abi::SESSION_FAILED && handle.shared.services.is_cancelled() {
            state.state = abi::SESSION_FINISHED;
        } else if state.state != abi::SESSION_FAILED
            && handle.shared.services.waiting.load(Ordering::Acquire)
        {
            state.state = abi::SESSION_WAITING;
        }
        unsafe { output.write(state) };
        Ok(())
    })
}
unsafe extern "C" fn frame(
    session: abi::Session,
    after: abi::FrameIdentity,
    output: *mut abi::FrameSurface,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        if output.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        let handle = unsafe { handle(session) }?;
        let published = handle
            .shared
            .frame
            .lock()
            .map_err(|_| invalid(abi::PANICKED))?;
        let identity = abi::FrameIdentity {
            session_epoch: handle.shared.services.session,
            output_epoch: 1,
            generation: published.generation,
        };
        let mut result = abi::FrameSurface {
            state: abi::FRAME_PENDING,
            reserved: 0,
            identity,
            timestamp_ns: published.timestamp_ns,
            info: handle.shared.info,
            cpu: abi::CpuLease {
                pixels: abi::Bytes::EMPTY,
                owner: std::ptr::null_mut(),
                release: None,
            },
        };
        if let Some(image) = &published.image {
            if after == identity {
                result.state = abi::FRAME_UNCHANGED;
            } else if let Some(lease) =
                shinki_emu_sdk::native::lease_cpu(image, &handle.shared.leases, |image| {
                    image.pixels()
                })
            {
                result.state = abi::FRAME_READY;
                result.cpu = lease;
            }
        }
        unsafe { output.write(result) };
        Ok(())
    })
}
unsafe extern "C" fn cancel(session: abi::Session) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Ok(handle) = unsafe { handle(session) } {
            handle.shared.services.cancel();
        }
    }));
}
unsafe extern "C" fn close(session: abi::Session, error: *mut abi::Error) -> abi::Status {
    boundary(error, || {
        if session.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        let mut owned = unsafe { Box::from_raw(session.cast::<Handle>()) };
        owned.shared.services.cancel();
        if let Some(worker) = owned.worker.take() {
            worker.join().map_err(|_| invalid(abi::PANICKED))??;
        }
        Ok(())
    })
}
unsafe extern "C" fn extension(
    name: abi::Bytes,
    version: u32,
    output: *mut *const std::ffi::c_void,
) -> abi::Status {
    unsafe { abi::extensions_v1(resolve_v1, name, version, output) }
}

unsafe extern "C" fn resolve_v1(
    name: abi::Bytes,
    version: u32,
    output: *mut *const c_void,
) -> abi::Status {
    if output.is_null() || !output.is_aligned() {
        return abi::INVALID_ARGUMENT;
    }
    unsafe { output.write(std::ptr::null()) };
    const STANDARD: shinki_emu_abi::StandardExtensions = shinki_emu_abi::standard_extensions!(
        Some(initialize),
        Some(probe),
        Some(control),
        Some(frame),
    );
    if let Some(table) = STANDARD.resolve(unsafe { name.as_slice(128) }.unwrap_or_default(), version) {
        unsafe { output.write(table) };
        return shinki_emu_abi::OK;
    }
    abi::UNSUPPORTED
}

#[test]
fn negotiate_native_v4() {
    use shinki_emu_abi as v4;
    let mut raw = &raw const API;
    unsafe {
        assert_eq!(shinki_emu_query(3, &mut raw), v4::UNSUPPORTED);
        assert!(raw.is_null());
        assert_eq!(shinki_emu_query(4, &mut raw), v4::OK);
        let api = raw.as_ref().unwrap();
        api.validate().unwrap();
        assert!(
            api.table::<v4::DiagnosticsSinkV1>(
                v4::DIAGNOSTICS_EXTENSION,
                v4::DiagnosticsSinkV1::HEADER
            )
            .unwrap()
            .unwrap()
            .initialize
            .is_some()
        );
        assert!(
            api.table::<v4::ProbeV1>(v4::PROBE_EXTENSION, v4::ProbeV1::HEADER)
                .unwrap()
                .unwrap()
                .probe
                .is_some()
        );
        assert!(
            api.table::<v4::SessionControlV1>(
                v4::SESSION_CONTROL_EXTENSION,
                v4::SessionControlV1::HEADER
            )
            .unwrap()
            .unwrap()
            .control
            .is_some()
        );
        assert!(
            api.table::<v4::CpuFrameV1>(v4::CPU_FRAME_EXTENSION, v4::CpuFrameV1::HEADER)
                .unwrap()
                .unwrap()
                .frame
                .is_some()
        );
        let mut table = raw.cast();
        assert_eq!(
            api.extension.unwrap()(v4::Bytes::new(v4::CPU_FRAME_EXTENSION), 2, &mut table),
            v4::INCOMPATIBLE
        );
        assert!(table.is_null());
    }
}
