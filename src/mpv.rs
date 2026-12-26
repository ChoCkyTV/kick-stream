//! Ligação mínima com a libmpv (carregada em tempo de execução) e
//! desenho do vídeo dentro da janela do egui via OpenGL.
use eframe::egui;
use eframe::glow::{self, HasContext as _};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

type Handle = *mut c_void;
type RenderCtx = *mut c_void;
type Callback = extern "C" fn(*mut c_void);
pub type ProcAddress = Arc<dyn Fn(&CStr) -> *const c_void + Send + Sync>;

#[repr(C)]
struct RawEvent {
    id: c_int,
    error: c_int,
    userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawEndFile {
    reason: c_int,
    error: c_int,
}

#[repr(C)]
struct Param {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct GlInit {
    get_proc_address: extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    ctx: *mut c_void,
}

#[repr(C)]
struct Fbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

macro_rules! api {
    ($($field:ident = $sym:literal : fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Api {
            $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            _lib: libloading::Library,
        }
        impl Api {
            unsafe fn load(path: &std::path::Path) -> Result<Self, libloading::Error> {
                unsafe {
                    let lib = libloading::Library::new(path)?;
                    Ok(Self { $($field: *lib.get($sym.to_bytes_with_nul())?,)* _lib: lib })
                }
            }
        }
    };
}

api! {
    create = c"mpv_create": fn() -> Handle;
    initialize = c"mpv_initialize": fn(Handle) -> c_int;
    destroy = c"mpv_terminate_destroy": fn(Handle);
    set_option = c"mpv_set_option_string": fn(Handle, *const c_char, *const c_char) -> c_int;
    command_async = c"mpv_command_async": fn(Handle, u64, *const *const c_char) -> c_int;
    get_string = c"mpv_get_property_string": fn(Handle, *const c_char) -> *mut c_char;
    free = c"mpv_free": fn(*mut c_void);
    wait_event = c"mpv_wait_event": fn(Handle, f64) -> *mut RawEvent;
    set_wakeup = c"mpv_set_wakeup_callback": fn(Handle, Callback, *mut c_void);
    render_create = c"mpv_render_context_create": fn(*mut RenderCtx, Handle, *mut Param) -> c_int;
    render_set_update = c"mpv_render_context_set_update_callback": fn(RenderCtx, Option<Callback>, *mut c_void);
    render_update = c"mpv_render_context_update": fn(RenderCtx) -> u64;
    render = c"mpv_render_context_render": fn(RenderCtx, *mut Param) -> c_int;
    render_free = c"mpv_render_context_free": fn(RenderCtx);
}

pub enum Event {
    /// O vídeo começou (ou voltou) a tocar.
    Playing,
    /// Acabou; não é enviado quando o próprio app troca de live.
    Ended,
    /// Caiu ou não abriu.
    Failed,
}

struct Target {
    fbo: glow::Framebuffer,
    texture: glow::Texture,
    size: (i32, i32),
}

struct Renderer {
    ctx: RenderCtx,
    target: Option<Target>,
}

/// Quem acorda a janela quando a libmpv tem novidade.
struct Waker {
    ctx: egui::Context,
    /// Numa aba escondida os quadros novos não redesenham nada.
    visible: AtomicBool,
}

struct Inner {
    waker: Box<Waker>,
    api: Api,
    handle: Handle,
    renderer: Mutex<Renderer>,
}

// SAFETY: a API cliente da libmpv é thread-safe; o contexto de desenho só é
// usado na thread do OpenGL e sempre atrás do Mutex.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

pub struct Mpv {
    inner: Arc<Inner>,
}

extern "C" fn wake(data: *mut c_void) {
    // SAFETY: `data` é o Waker guardado em `Inner`, que só some depois da libmpv.
    unsafe { &*(data as *const Waker) }.ctx.request_repaint();
}

extern "C" fn wake_frame(data: *mut c_void) {
    // SAFETY: como em `wake`.
    let waker = unsafe { &*(data as *const Waker) };
    if waker.visible.load(Relaxed) {
        waker.ctx.request_repaint();
    }
}

extern "C" fn proc_address(data: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: `data` aponta para o ProcAddress vivo durante a criação do contexto.
    unsafe { (*(data as *const ProcAddress))(CStr::from_ptr(name)) as *mut c_void }
}

impl Mpv {
    /// Precisa ser chamado com o contexto OpenGL do egui ativo.
    pub fn new(
        egui_ctx: &egui::Context,
        get_proc: ProcAddress,
        volume: f32,
    ) -> Result<Self, String> {
        let dll = std::env::current_exe().unwrap_or_default().with_file_name("libmpv-2.dll");
        unsafe {
            let api = Api::load(&dll)
                .map_err(|e| format!("Não consegui carregar {}: {e}", dll.display()))?;
            let handle = (api.create)();
            if handle.is_null() {
                return Err("A libmpv não iniciou.".into());
            }
            let volume = volume.round().to_string();
            // Direto na placa em NVIDIA; nas outras (AMD, Intel), pelo Direct3D 11;
            // sem nenhuma das duas, a libmpv decodifica no processador.
            // KICK_HWDEC força outro modo de decodificação, para diagnóstico.
            let hwdec = std::env::var("KICK_HWDEC").unwrap_or_else(|_| "nvdec,d3d11va-copy".into());
            for (k, v) in [
                ("vo", "libmpv"),
                ("hwdec", &hwdec),
                ("terminal", "no"),
                ("config", "no"),
                ("ytdl", "no"),
                ("idle", "yes"),
                ("osd-level", "0"),
                ("sid", "no"),
                ("user-agent", crate::account::USER_AGENT),
                ("audio-client-name", "Kick Stream"),
                ("network-timeout", "15"),
                // Live não precisa de cache grande nem de voltar no tempo.
                ("demuxer-max-bytes", "48MiB"),
                ("demuxer-max-back-bytes", "0"),
                // O egui controla a troca de quadros.
                ("video-timing-offset", "0"),
                ("volume", &volume),
            ] {
                let (ck, cv) = (CString::new(k).unwrap(), CString::new(v).unwrap());
                let err = (api.set_option)(handle, ck.as_ptr(), cv.as_ptr());
                debug_assert!(err >= 0, "opção {k}={v}: erro {err}");
            }
            if (api.initialize)(handle) < 0 {
                (api.destroy)(handle);
                return Err("A libmpv não inicializou.".into());
            }

            let waker = Box::new(Waker { ctx: egui_ctx.clone(), visible: AtomicBool::new(true) });
            let data = &*waker as *const Waker as *mut c_void;
            (api.set_wakeup)(handle, wake, data);

            let mut init = GlInit {
                get_proc_address: proc_address,
                ctx: &get_proc as *const ProcAddress as *mut c_void,
            };
            let mut params = [
                Param { kind: 1, data: c"opengl".as_ptr() as *mut c_void },
                Param { kind: 2, data: &mut init as *mut _ as *mut c_void },
                Param { kind: 0, data: null_mut() },
            ];
            let mut ctx: RenderCtx = null_mut();
            let err = (api.render_create)(&mut ctx, handle, params.as_mut_ptr());
            if err < 0 {
                (api.destroy)(handle);
                return Err(format!("O vídeo por OpenGL não iniciou (erro {err})."));
            }
            (api.render_set_update)(ctx, Some(wake_frame), data);
            let renderer = Mutex::new(Renderer { ctx, target: None });
            Ok(Self { inner: Arc::new(Inner { waker, api, handle, renderer }) })
        }
    }

    fn command(&self, args: &[&str]) {
        let args: Vec<CString> = args.iter().filter_map(|a| CString::new(*a).ok()).collect();
        let mut ptrs: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(null_mut());
        unsafe { (self.inner.api.command_async)(self.inner.handle, 0, ptrs.as_ptr()) };
    }

    pub fn load(&self, url: &str) {
        self.command(&["loadfile", url, "replace"]);
    }

    /// Abre já no segundo `start`.
    pub fn load_at(&self, url: &str, start: f64) {
        self.command(&["loadfile", url, "replace", "-1", &format!("start={start:.1}")]);
    }

    pub fn seek(&self, to: f64) {
        self.command(&["seek", &format!("{to:.1}"), "absolute"]);
    }

    pub fn number(&self, property: &str) -> Option<f64> {
        self.get(property)?.parse().ok()
    }

    pub fn stop(&self) {
        self.command(&["stop"]);
    }

    pub fn set(&self, property: &str, value: &str) {
        self.command(&["set", property, value]);
    }

    pub fn get(&self, property: &str) -> Option<String> {
        let name = CString::new(property).ok()?;
        unsafe {
            let p = (self.inner.api.get_string)(self.inner.handle, name.as_ptr());
            if p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.inner.api.free)(p as *mut c_void);
            Some(s)
        }
    }

    pub fn poll(&self) -> Vec<Event> {
        let mut out = Vec::new();
        loop {
            // SAFETY: o ponteiro vale até a próxima chamada de wait_event.
            let ev = unsafe { &*(self.inner.api.wait_event)(self.inner.handle, 0.0) };
            match ev.id {
                0 => return out,
                21 => out.push(Event::Playing),
                7 => {
                    let reason = unsafe { (*(ev.data as *const RawEndFile)).reason };
                    match reason {
                        0 => out.push(Event::Ended),
                        4 => out.push(Event::Failed),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    /// Forma do egui que desenha o quadro atual em `rect`.
    pub fn shape(&self, rect: egui::Rect) -> egui::PaintCallback {
        let inner = self.inner.clone();
        egui::PaintCallback {
            rect,
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |info, painter| {
                let vp = info.viewport_in_pixels();
                let area = [vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px];
                inner.paint(painter.gl(), area, painter.intermediate_fbo());
            })),
        }
    }

    pub fn set_visible(&self, visible: bool) {
        self.inner.waker.visible.store(visible, Relaxed);
    }

    /// Libera os recursos de vídeo; chamar com o OpenGL ainda ativo.
    pub fn shutdown(&self, gl: Option<&glow::Context>) {
        if self.inner.free_video(gl) {
            unsafe { (self.inner.api.destroy)(self.inner.handle) };
        }
    }

    /// Como `shutdown`, mas durante o desenho e sem travar a janela.
    pub fn release(&self, rect: egui::Rect) -> egui::PaintCallback {
        let inner = self.inner.clone();
        egui::PaintCallback {
            rect,
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |_, painter| {
                if inner.free_video(Some(painter.gl())) {
                    let inner = inner.clone();
                    std::thread::spawn(move || unsafe { (inner.api.destroy)(inner.handle) });
                }
            })),
        }
    }

    pub fn closed(&self) -> bool {
        self.inner.renderer.lock().unwrap().ctx.is_null()
    }
}

impl Inner {
    /// `true` se foi esta chamada que liberou.
    fn free_video(&self, gl: Option<&glow::Context>) -> bool {
        let mut r = self.renderer.lock().unwrap();
        if r.ctx.is_null() {
            return false;
        }
        unsafe {
            (self.api.render_set_update)(r.ctx, None, null_mut());
            (self.api.render_free)(r.ctx);
            r.ctx = null_mut();
            if let (Some(gl), Some(t)) = (gl, r.target.take()) {
                gl.delete_framebuffer(t.fbo);
                gl.delete_texture(t.texture);
            }
        }
        true
    }

    fn paint(&self, gl: &glow::Context, [x, y, w, h]: [i32; 4], screen: Option<glow::Framebuffer>) {
        let mut r = self.renderer.lock().unwrap();
        if r.ctx.is_null() || w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            let new_frame = (self.api.render_update)(r.ctx) & 1 != 0;
            let resized = r.target.as_ref().is_none_or(|t| t.size != (w, h));
            if resized {
                if let Some(t) = r.target.take() {
                    gl.delete_framebuffer(t.fbo);
                    gl.delete_texture(t.texture);
                }
                r.target = create_target(gl, w, h);
            }
            let Some(target) = &r.target else { return };
            if new_frame || resized {
                gl.disable(glow::SCISSOR_TEST);
                gl.disable(glow::BLEND);
                let mut fbo = Fbo {
                    fbo: target.fbo.0.get() as c_int,
                    w,
                    h,
                    internal_format: glow::RGBA8 as c_int,
                };
                let (mut flip, mut block): (c_int, c_int) = (1, 0);
                let mut params = [
                    Param { kind: 3, data: &mut fbo as *mut _ as *mut c_void },
                    Param { kind: 4, data: &mut flip as *mut _ as *mut c_void },
                    Param { kind: 12, data: &mut block as *mut _ as *mut c_void },
                    Param { kind: 0, data: null_mut() },
                ];
                (self.api.render)(r.ctx, params.as_mut_ptr());
            }
            // A libmpv deixa o recorte dela ativo, o que cortaria a cópia.
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(target.fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, screen);
            gl.blit_framebuffer(
                0, 0, w, h, x, y, x + w, y + h, glow::COLOR_BUFFER_BIT, glow::NEAREST,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            gl.enable(glow::SCISSOR_TEST);
        }
    }
}

unsafe fn create_target(gl: &glow::Context, w: i32, h: i32) -> Option<Target> {
    unsafe {
        let texture = gl.create_texture().ok()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.tex_image_2d(
            glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(None),
        );
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        let fbo = gl.create_framebuffer().ok()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0,
        );
        Some(Target { fbo, texture, size: (w, h) })
    }
}
