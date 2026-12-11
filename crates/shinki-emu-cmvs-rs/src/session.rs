use crate::{
    Command, Failure, Published, Shared, abi, config::Settings, failed, invalid, platform::Backend,
};
use cmvs_core::{
    FormatError,
    host::input::KeyBindings,
    profile::SelectionError,
    render::raster::RgbaImage,
    runtime::{
        FrameBudget, FrameDriver, FrameOutcome, Runtime, RuntimeEvent as CmvsEvent, SaveStorage,
    },
};
use cmvs_desktop::{font::FontRenderer, game_input::GameInput};
use cmvs_host::{EncodingPolicy, GameBootstrap, KeyBindingPolicy, SessionConfig};
use shinki_emu_sdk::{
    native::ServiceContext,
    runtime::{KeyCode, KeyState, PointerButton, RuntimeEvent},
};
use std::{
    cell::Cell,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::AtomicUsize,
        mpsc::{Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};

fn check(services: &ServiceContext) -> Result<(), Failure> {
    if services.is_cancelled() {
        Err(invalid(abi::CANCELLED))
    } else {
        Ok(())
    }
}
fn upstream(error: Box<dyn std::error::Error + Send + Sync>) -> Failure {
    let mut cause = Some(error.as_ref() as &dyn std::error::Error);
    while let Some(current) = cause {
        if let Some(
            selection @ (SelectionError::UnknownGame(_) | SelectionError::UnknownBinary { .. }),
        ) = current.downcast_ref::<SelectionError>()
        {
            return Failure::new(
                abi::NO_MATCH,
                "CMVS_RS_UPSTREAM_NO_MATCH",
                selection.to_string(),
            );
        }
        if let Some(unsupported) = current.downcast_ref::<crate::platform::Unsupported>() {
            return Failure::new(abi::UNSUPPORTED, "CMVS_RS_HOST_UNSUPPORTED", unsupported.0);
        }
        if let Some(host) = current.downcast_ref::<crate::platform::HostFailure>() {
            return Failure::new(host.status, "CMVS_RS_HOST_REQUEST", host.to_string());
        }
        cause = current.source();
    }
    failed(error.to_string())
}
pub fn run(
    path: &str,
    settings: Settings,
    window: abi::WindowState,
    services: Arc<ServiceContext>,
    commands: Receiver<Command>,
    ready: &SyncSender<Result<Arc<Shared>, Failure>>,
) -> Result<(), Failure> {
    check(&services)?;
    let root = Path::new(path)
        .canonicalize()
        .map_err(|e| failed(e.to_string()))?;
    let policy = match settings.encoding.as_deref().unwrap_or("auto") {
        "auto" => EncodingPolicy::AutoStrict(
            "cannot reliably detect startup text encoding; select an explicit encoding",
        ),
        name => EncodingPolicy::Explicit(
            cmvs_desktop::text_codec::parse(name).map_err(|e| failed(e.to_string()))?,
        ),
    };
    let bootstrap = GameBootstrap::load(
        cmvs_host::default_host_fs(),
        &root,
        settings.profile.as_deref(),
        policy,
    )
    .map_err(upstream)?;
    let encoding = bootstrap.encoding;
    check(&services)?;
    let font = settings
        .font
        .as_ref()
        .map(|path| {
            FontRenderer::read(path, settings.font_face)
                .map(|font| font.with_text_encoding(encoding))
        })
        .transpose()
        .map_err(upstream)?;
    let saves = settings
        .user
        .clone()
        .map_or(SaveStorage::ReadOnly, SaveStorage::UserDirectory);
    let (mut startup, bindings) = bootstrap
        .open_runtime(
            font.as_ref(),
            SessionConfig {
                saves,
                user_font_dir: settings.user,
                block_unreviewed: settings.block_unreviewed,
                block_presumed: settings.block_presumed,
                record_text: font.is_some(),
                save_clock: true,
                key_bindings: KeyBindingPolicy::Required,
                ..SessionConfig::single_threaded()
            },
        )
        .map_err(upstream)?;
    check(&services)?;
    let audio = cmvs_audio::NativeAudio::new(&root).map_err(upstream)?;
    let audio_control = audio.host_control();
    startup
        .set_audio_backend(Box::new(audio))
        .map_err(upstream)?;
    check(&services)?;
    let canvas = startup.screen_size();
    let extent = abi::Extent {
        width: canvas[0],
        height: canvas[1],
    };
    let info = abi::SurfaceInfo {
        kind: abi::SURFACE_CPU,
        pixel_format: abi::PIXEL_RGBA8,
        color: abi::COLOR_SRGB,
        alpha: abi::ALPHA_OPAQUE,
        rows: abi::ROWS_TOP_DOWN,
        logical: extent,
        raster: extent,
        stride: u64::from(canvas[0]) * 4,
    };
    info.validate().map_err(invalid)?;
    let geometry = roukaku_media_core::Extent2D {
        width: canvas[0],
        height: canvas[1],
    };
    let shared = Arc::new(Shared {
        services: services.clone(),
        info,
        canvas: shinki_emu_sdk::StageCanvas::new(geometry, geometry)
            .map_err(|e| failed(e.to_string()))?,
        frame: Mutex::new(Published {
            image: None,
            generation: 0,
            timestamp_ns: 0,
        }),
        leases: Arc::new(AtomicUsize::new(0)),
        state: Mutex::new(abi::SessionState {
            state: if window.suspended != 0 {
                abi::SESSION_PAUSED
            } else {
                abi::SESSION_RUNNING
            },
            flags: 0,
            context_epoch: 1,
            output_epoch: 1,
            error: abi::Error::default(),
        }),
    });
    let mut backend = Backend {
        shared: shared.clone(),
        encoding,
        font,
        windowed_size: [window.drawable_width, window.drawable_height],
        request_id: Cell::new(0),
        preferences: startup.display_preferences(),
    };
    let mut input = GameInput::default();
    input.set_screen_size(
        cmvs_core::render::viewport::ScreenSize::new(canvas).map_err(|e| failed(e.to_string()))?,
    );
    // Native ABI coordinates have already been inverse-mapped to the engine canvas.
    input.set_aspect_mode(3);
    input.focus(window.focused != 0, startup.input_mut());
    startup.set_focused(window.focused != 0);
    if ready.send(Ok(shared.clone())).is_err() {
        services.cancel();
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let result = pump(
            &mut startup,
            &mut backend,
            &mut input,
            &bindings,
            &audio_control,
            &commands,
            window.suspended != 0,
        );
        match result {
            Err(error) if services.is_cancelled() && error.status == abi::CANCELLED => {}
            result => result?,
        }
        // Same explicit persistence entry as the desktop host; no adapter path policy.
        startup
            .save_preferences(backend.preferences)
            .map_err(upstream)?;
        Ok(())
    }))
    .unwrap_or_else(|_| {
        Err(Failure::new(
            abi::PANICKED,
            "CMVS_RS_WORKER_PANIC",
            "upstream session panicked",
        ))
    });
    {
        let mut state = shared.state.lock().map_err(|_| invalid(abi::PANICKED))?;
        state.state = if result.is_err() {
            abi::SESSION_FAILED
        } else {
            abi::SESSION_FINISHED
        };
        if let Err(error) = &result {
            state.error = error.diagnostic();
        }
    }
    result
}
fn complete_movie_canvas(
    image: &RgbaImage,
    [width, height]: [u32; 2],
) -> Result<RgbaImage, FormatError> {
    if [image.width(), image.height()] != [width, height] {
        return cmvs_desktop::movie_canvas(image, [width, height], false);
    }
    // Desktop composites exact-size CMV8 frames over black at presentation.
    // Produce the same complete canvas here; the ABI host does not blend layers.
    if image
        .pixels()
        .as_chunks::<4>()
        .0
        .iter()
        .all(|pixel| pixel[3] == 255)
    {
        return Ok(image.clone());
    }
    let mut pixels = Vec::with_capacity(image.pixels().len());
    for &[r, g, b, a] in image.pixels().as_chunks::<4>().0 {
        if a == 255 {
            pixels.extend_from_slice(&[r, g, b, a]);
        } else {
            let over_black = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            pixels.extend_from_slice(&[over_black(r), over_black(g), over_black(b), 255]);
        }
    }
    RgbaImage::new(width, height, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_movie_canvas_flattens_alpha_before_presentation() {
        let pixels = [200, 100, 40, 128, 1, 2, 3, 0, 4, 5, 6, 255];
        let video = RgbaImage::new(3, 1, pixels.to_vec()).unwrap();
        let expected = [[100, 50, 20, 255], [0, 0, 0, 255], [4, 5, 6, 255]];
        let exact = complete_movie_canvas(&video, [3, 1]).unwrap();
        assert_eq!(exact.pixels(), expected.as_flattened());

        let resized = complete_movie_canvas(&video, [6, 2]).unwrap();
        let row = [
            expected[0],
            expected[0],
            expected[1],
            expected[1],
            expected[2],
            expected[2],
        ];
        assert_eq!(resized.pixels(), row.as_flattened().repeat(2));
        assert_eq!(video.pixels(), pixels);
    }
}

fn pump(
    startup: &mut Runtime,
    backend: &mut Backend,
    input: &mut GameInput,
    bindings: &KeyBindings,
    audio: &cmvs_audio::HostAudioControl,
    commands: &Receiver<Command>,
    mut suspended: bool,
) -> Result<(), Failure> {
    let shared = backend.shared.clone();
    let canvas = startup.screen_size();
    let start = Instant::now();
    let mut last_frame = start;
    let mut driver = FrameDriver::default();
    let mut next = start;
    let mut controlled_pause = false;
    let mut paused = suspended;
    let mut cursor_visibility = cmvs_core::format::cursor::CursorVisibility::default();
    let mut cursor_shown = true;
    audio.set_active(!paused);
    while !shared.services.is_cancelled() {
        let timeout = next
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(10));
        match commands.recv_timeout(timeout) {
            Ok(command) => {
                match command {
                    Command::Control(value) => {
                        controlled_pause = value == abi::CONTROL_PAUSE;
                    }
                    Command::Input(events) => {
                        for event in events {
                            match event {
                                RuntimeEvent::Key { code, state, .. } => {
                                    if let Some(code) = key(code) {
                                        input.key(code, state != KeyState::Released);
                                    }
                                }
                                RuntimeEvent::PointerMove { x, y } => {
                                    input.pointer(f64::from(x), f64::from(y))
                                }
                                RuntimeEvent::PointerButton { button, state } => input.button(
                                    match button {
                                        PointerButton::Primary => winit::event::MouseButton::Left,
                                        PointerButton::Secondary => {
                                            winit::event::MouseButton::Right
                                        }
                                        PointerButton::Middle => winit::event::MouseButton::Middle,
                                        PointerButton::Back => winit::event::MouseButton::Back,
                                        PointerButton::Forward => {
                                            winit::event::MouseButton::Forward
                                        }
                                    },
                                    state != KeyState::Released,
                                ),
                                RuntimeEvent::Wheel { delta_y, .. } => {
                                    input.wheel(f64::from(delta_y))
                                }
                                RuntimeEvent::WindowFocused { focused } => {
                                    input.focus(focused, startup.input_mut());
                                    startup.set_focused(focused);
                                }
                                RuntimeEvent::WindowSuspended { suspended: value } => {
                                    suspended = value
                                }
                                RuntimeEvent::WindowResized { width, height } => {
                                    backend.windowed_size = [width, height]
                                }
                                // The upstream input adapter consumes physical controls, not IME text.
                                RuntimeEvent::TextInput { .. }
                                | RuntimeEvent::WindowVisibility { .. } => {}
                            }
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let next_pause = controlled_pause || suspended;
        if next_pause != paused {
            paused = next_pause;
            audio.set_active(!paused);
            last_frame = Instant::now();
            driver.suspend();
            shared
                .state
                .lock()
                .map_err(|_| invalid(abi::PANICKED))?
                .state = if paused {
                abi::SESSION_PAUSED
            } else {
                abi::SESSION_RUNNING
            };
        }
        if shared.services.is_cancelled() {
            break;
        }
        if paused {
            next = Instant::now() + Duration::from_millis(10);
            continue;
        }
        if Instant::now() < next {
            continue;
        }
        if driver.needs_input() {
            driver.sample_input(startup.input_mut(), |state| {
                input.frame(bindings, canvas, state)
            });
            let position = input.cursor_position(canvas);
            let visible = cursor_visibility.update(
                start.elapsed().as_millis() as u32,
                startup.settings().cursor_auto_clear(),
                position.is_some(),
                position.unwrap_or_default(),
            );
            let visible = position.is_none() || visible;
            if visible != cursor_shown {
                backend
                    .request(
                        abi::WINDOW_POINTER,
                        |request| {
                            request.flags = abi::POINTER_SET_VISIBILITY
                                | if visible { abi::POINTER_VISIBLE } else { 0 };
                        },
                        &mut [],
                    )
                    .map_err(upstream)?;
                cursor_shown = visible;
            }
        }
        let outcome = driver.run_slice(
            startup,
            &mut FrameBudget::time(Duration::from_millis(8)),
            |runtime| {
                check(&shared.services)?;
                runtime
                    .tick(backend)
                    .map_err(|error| upstream(Box::new(error)))
            },
        )?;
        let now = Instant::now();
        match outcome {
            FrameOutcome::BudgetExhausted => {
                next = now;
                continue;
            }
            FrameOutcome::Inactive => {
                startup.poll_audio_output().map_err(upstream)?;
            }
            FrameOutcome::Stopped(CmvsEvent::Quit) => return Ok(()),
            FrameOutcome::Stopped(event) => {
                return Err(failed(format!("upstream stopped: {event:?}")));
            }
            FrameOutcome::Yield => {}
        }
        let delta = now
            .duration_since(last_frame)
            .as_millis()
            .min(u128::from(u32::MAX)) as u32;
        last_frame = now;
        if driver.finish_frame(startup, delta).map_err(upstream)? {
            let image = cmvs_host::compose_cpu_frame(startup, backend.font.as_mut(), false)
                .map_err(upstream)?;
            let image = if startup.movie_frame().is_some() {
                complete_movie_canvas(&image, canvas).map_err(|error| failed(error.to_string()))?
            } else {
                image
            };
            if startup.capture_due() {
                startup.supply_capture(image.clone()).map_err(upstream)?;
            }
            let mut frame = shared.frame.lock().map_err(|_| invalid(abi::PANICKED))?;
            if frame.image.as_deref() != Some(&image) {
                frame.generation = frame
                    .generation
                    .checked_add(1)
                    .ok_or_else(|| failed("frame generation exhausted"))?;
                frame.image = Some(Arc::new(image));
                frame.timestamp_ns = start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
            }
        }
        if let Some([x, y]) = startup.input_mut().take_warp() {
            use shinki_emu_sdk::runtime::{PointerRequest, WindowCommand};
            shinki_emu_sdk::native::window_request(
                &shared.services,
                backend.request_id.get() + 1,
                &WindowCommand::SetPointer(PointerRequest {
                    logical_x: Some(x),
                    logical_y: Some(y),
                    visible: None,
                    autohide_ms: None,
                }),
            )?;
            backend.request_id.set(backend.request_id.get() + 1);
            input.warp(canvas, [x, y]);
        }
        next = now + Duration::from_millis(16);
    }
    Ok(())
}
fn key(code: KeyCode) -> Option<winit::keyboard::KeyCode> {
    use winit::keyboard::KeyCode as W;
    macro_rules! keys { ($($from:ident => $to:ident),* $(,)?) => { match code { $(KeyCode::$from => Some(W::$to),)* KeyCode::Unknown => None } }; }
    keys! {
        A=>KeyA, B=>KeyB, C=>KeyC, D=>KeyD, E=>KeyE, F=>KeyF, G=>KeyG, H=>KeyH, I=>KeyI, J=>KeyJ, K=>KeyK, L=>KeyL, M=>KeyM,
        N=>KeyN, O=>KeyO, P=>KeyP, Q=>KeyQ, R=>KeyR, S=>KeyS, T=>KeyT, U=>KeyU, V=>KeyV, W=>KeyW, X=>KeyX, Y=>KeyY, Z=>KeyZ,
        Digit0=>Digit0, Digit1=>Digit1, Digit2=>Digit2, Digit3=>Digit3, Digit4=>Digit4, Digit5=>Digit5, Digit6=>Digit6, Digit7=>Digit7, Digit8=>Digit8, Digit9=>Digit9,
        Escape=>Escape, Enter=>Enter, Tab=>Tab, Backspace=>Backspace, Space=>Space, Insert=>Insert, Delete=>Delete, Home=>Home, End=>End, PageUp=>PageUp, PageDown=>PageDown,
        ArrowLeft=>ArrowLeft, ArrowRight=>ArrowRight, ArrowUp=>ArrowUp, ArrowDown=>ArrowDown, ControlLeft=>ControlLeft, ControlRight=>ControlRight, ShiftLeft=>ShiftLeft, ShiftRight=>ShiftRight,
        AltLeft=>AltLeft, AltRight=>AltRight, F1=>F1, F2=>F2, F3=>F3, F4=>F4, F5=>F5, F6=>F6, F7=>F7, F8=>F8, F9=>F9, F10=>F10, F11=>F11, F12=>F12,
        Numpad0=>Numpad0, Numpad1=>Numpad1, Numpad2=>Numpad2, Numpad3=>Numpad3, Numpad4=>Numpad4, Numpad5=>Numpad5, Numpad6=>Numpad6, Numpad7=>Numpad7, Numpad8=>Numpad8, Numpad9=>Numpad9,
        NumpadEnter=>NumpadEnter, NumpadAdd=>NumpadAdd, NumpadSubtract=>NumpadSubtract, NumpadMultiply=>NumpadMultiply, NumpadDivide=>NumpadDivide,
        Minus=>Minus, Equals=>Equal, Comma=>Comma, Period=>Period, Slash=>Slash, Semicolon=>Semicolon, Apostrophe=>Quote, BracketLeft=>BracketLeft, BracketRight=>BracketRight, Backslash=>Backslash, Grave=>Backquote,
    }
}
