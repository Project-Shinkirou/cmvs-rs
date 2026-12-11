use crate::{Shared, abi};
use cmvs_core::{
    host::platform::{PlatformBackend, PlatformRequest},
    render::raster::RgbaImage,
};
use cmvs_desktop::{TextEncoding, font::FontRenderer};
use std::{
    cell::Cell,
    error::Error,
    sync::{Arc, atomic::Ordering},
};

#[derive(Debug)]
pub struct Unsupported(pub &'static str);
impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl Error for Unsupported {}
fn unsupported(message: &'static str) -> Box<dyn Error + Send + Sync> {
    tracing::error!(
        event = "cmvs-rs.host.unsupported",
        request = message,
        "C ABI v3 lacks required host capability"
    );
    Box::new(Unsupported(message))
}
#[derive(Debug)]
pub struct HostFailure {
    pub status: abi::Status,
    kind: u32,
}
impl std::fmt::Display for HostFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "host window request {} failed with status {}",
            self.kind, self.status
        )
    }
}
impl Error for HostFailure {}
static CURSOR_WARNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub struct Backend {
    pub shared: Arc<Shared>,
    pub encoding: TextEncoding,
    pub font: Option<FontRenderer>,
    pub windowed_size: [u32; 2],
    pub request_id: Cell<u64>,
    pub preferences: cmvs_core::host::settings::DisplayPreferences,
}
impl Backend {
    pub fn request(
        &self,
        kind: u32,
        configure: impl FnOnce(&mut abi::WindowRequest),
        text: &mut [u8],
    ) -> Result<abi::WindowResult, Box<dyn Error + Send + Sync>> {
        let services = &self.shared.services;
        if services.is_cancelled() {
            return Err(Box::new(HostFailure {
                status: abi::CANCELLED,
                kind,
            }));
        }
        let service = services
            .window
            .ok_or_else(|| unsupported("WindowService: host service unavailable"))?;
        let callback = service
            .request
            .ok_or_else(|| unsupported("WindowService: request callback unavailable"))?;
        let id = self
            .request_id
            .get()
            .checked_add(1)
            .ok_or("window request identity exhausted")?;
        self.request_id.set(id);
        let mut request = abi::WindowRequest {
            session_epoch: services.session,
            context_epoch: services.epoch.load(Ordering::Acquire),
            request_id: id,
            kind,
            flags: 0,
            text: abi::Bytes::EMPTY,
            pixels: abi::Bytes::EMPTY,
            width: 0,
            height: 0,
            x: 0,
            y: 0,
            autohide_ms: 0,
            buttons: std::ptr::null(),
            button_count: 0,
            caption: abi::Bytes::EMPTY,
            initial_text: abi::Bytes::EMPTY,
        };
        configure(&mut request);
        let mut result = abi::WindowResult {
            selected_button: 0,
            reserved: 0,
            valid_fields: 0,
            fullscreen: 0,
            width: 0,
            height: 0,
            x: 0,
            y: 0,
            input: abi::TextBuffer {
                data: text.as_mut_ptr(),
                capacity: text.len(),
                len: 0,
            },
            visible: 0,
            minimized: 0,
        };
        let mut error = abi::Error::default();
        services.waiting.store(true, Ordering::Release);
        let status = unsafe { callback(service.context, &request, &mut result, &mut error) };
        services.waiting.store(false, Ordering::Release);
        if status != abi::OK {
            return Err(Box::new(HostFailure { status, kind }));
        }
        if result.input.data != text.as_mut_ptr()
            || result.input.capacity != text.len()
            || result.input.len > text.len()
        {
            return Err("host returned an invalid window text buffer".into());
        }
        Ok(result)
    }
    fn query(&self) -> Result<abi::WindowResult, Box<dyn Error + Send + Sync>> {
        self.request(abi::WINDOW_QUERY_STATE, |_| {}, &mut [])
    }
}
impl PlatformBackend for Backend {
    fn select_fullscreen_monitor(
        &mut self,
        _mode: u32,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        Err(unsupported(
            "FullscreenMonitor: no display enumeration/selection fields",
        ))
    }
    fn display_count(&self) -> Result<u32, Box<dyn Error + Send + Sync>> {
        Err(unsupported("DisplayCount: no display enumeration fields"))
    }
    fn aspect_mode(&self) -> Result<u32, Box<dyn Error + Send + Sync>> {
        Err(unsupported(
            "AspectMode query: no presentation policy fields",
        ))
    }
    fn aspect_scaling(&self) -> Result<bool, Box<dyn Error + Send + Sync>> {
        Err(unsupported(
            "AspectScaling query: no presentation policy fields",
        ))
    }
    fn logical_size(&self) -> [u32; 2] {
        [
            self.shared.info.logical.width,
            self.shared.info.logical.height,
        ]
    }
    fn read_device_frame(&mut self) -> Result<RgbaImage, Box<dyn Error + Send + Sync>> {
        self.shared
            .frame
            .lock()
            .map_err(|_| "frame lock poisoned")?
            .image
            .as_deref()
            .cloned()
            .ok_or_else(|| "no completed engine frame".into())
    }
    fn window_size(&self) -> Result<[u32; 2], Box<dyn Error + Send + Sync>> {
        let result = self.query()?;
        if result.valid_fields & abi::WINDOW_RESULT_SIZE == 0 {
            return Err("host cannot observe window size".into());
        }
        Ok([result.width, result.height])
    }
    fn windowed_size(&self) -> Result<[u32; 2], Box<dyn Error + Send + Sync>> {
        if self.fullscreen()? {
            Ok(self.windowed_size)
        } else {
            self.window_size()
        }
    }
    fn fullscreen(&self) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let result = self.query()?;
        if result.valid_fields & abi::WINDOW_RESULT_MODE == 0 {
            return Err("host cannot observe fullscreen mode".into());
        }
        Ok(result.fullscreen != abi::FULLSCREEN_WINDOWED)
    }
    fn pixel_shader_major(&self) -> Result<u8, Box<dyn Error + Send + Sync>> {
        Ok(0)
    }
    fn render_mode(&self) -> Result<u32, Box<dyn Error + Send + Sync>> {
        Ok(0)
    }
    fn resizable(&self) -> Result<bool, Box<dyn Error + Send + Sync>> {
        Ok(self.shared.services.window.is_some())
    }
    fn stretch_filter_supported(&self) -> Result<bool, Box<dyn Error + Send + Sync>> {
        Ok(false)
    }
    fn linear_stretch_supported(&self) -> Result<bool, Box<dyn Error + Send + Sync>> {
        Ok(false)
    }
    fn choose_font(
        &mut self,
        current: &[u8],
    ) -> Result<Option<Vec<u8>>, Box<dyn Error + Send + Sync>> {
        let name = match &self.font {
            Some(font) => font.family_name(current)?,
            None => cmvs_desktop::text_codec::decode(self.encoding, current)?,
        };
        let buttons = [
            abi::WindowButton {
                id: 1,
                reserved: 0,
                label: abi::Bytes::new(b"OK"),
            },
            abi::WindowButton {
                id: 2,
                reserved: 0,
                label: abi::Bytes::new(b"Cancel"),
            },
        ];
        let mut text = vec![0; abi::MAX_MODAL_TEXT];
        let result = self.request(
            abi::WINDOW_MODAL,
            |r| {
                r.flags = abi::MODAL_TEXT_INPUT;
                r.caption = abi::Bytes::new(b"Font family");
                r.initial_text = abi::Bytes::new(name.as_bytes());
                r.buttons = buttons.as_ptr();
                r.button_count = buttons.len();
            },
            &mut text,
        )?;
        if result.valid_fields & abi::WINDOW_RESULT_MODAL == 0 {
            return Err("host did not answer font selection".into());
        }
        match result.selected_button {
            2 => Ok(None),
            1 => {
                let selected = std::str::from_utf8(&text[..result.input.len])?;
                Ok(Some(match &self.font {
                    Some(font) => font.select_unicode_face(selected)?,
                    None => cmvs_desktop::text_codec::encode(self.encoding, selected)?,
                }))
            }
            _ => Err("host returned an unknown font dialog button".into()),
        }
    }
    fn apply(&mut self, request: &PlatformRequest) -> Result<(), Box<dyn Error + Send + Sync>> {
        match request {
            PlatformRequest::Title(bytes) => {
                let title = cmvs_desktop::text_codec::decode(self.encoding, bytes)?;
                self.request(
                    abi::WINDOW_TITLE,
                    |r| r.text = abi::Bytes::new(title.as_bytes()),
                    &mut [],
                )?;
            }
            PlatformRequest::Fullscreen(value) => {
                self.request(
                    abi::WINDOW_FULLSCREEN,
                    |r| {
                        r.flags = if *value {
                            abi::FULLSCREEN_BORDERLESS
                        } else {
                            abi::FULLSCREEN_WINDOWED
                        }
                    },
                    &mut [],
                )?;
                self.preferences.fullscreen = *value;
            }
            PlatformRequest::WindowSize(size) => {
                if !self.fullscreen()? {
                    self.request(
                        abi::WINDOW_SIZE,
                        |r| {
                            r.width = size[0];
                            r.height = size[1];
                        },
                        &mut [],
                    )?;
                }
                self.windowed_size = *size;
            }
            PlatformRequest::Icon { bytes, .. } => {
                let icon = cmvs_desktop::decode_icon(bytes)?;
                self.request(
                    abi::WINDOW_ICON,
                    |r| {
                        r.width = icon.width;
                        r.height = icon.height;
                        r.pixels = abi::Bytes::new(&icon.rgba);
                    },
                    &mut [],
                )?;
            }
            PlatformRequest::Cursor { .. } => {
                if !CURSOR_WARNING.swap(true, Ordering::AcqRel) {
                    tracing::warn!(
                        event = "cmvs-rs.host.cursor_shape_unavailable",
                        "WINDOW_POINTER has no cursor bitmap field; using Host default cursor"
                    );
                }
            }
            PlatformRequest::FullscreenMonitor(_) => {
                return Err(unsupported(
                    "FullscreenMonitor: no display enumeration/selection fields",
                ));
            }
            PlatformRequest::AspectMode(_)
            | PlatformRequest::AspectScaling(_)
            | PlatformRequest::RenderMode(_) => {
                return Err(unsupported("Presentation policy: no aspect/filter fields"));
            }
        }
        Ok(())
    }
}
