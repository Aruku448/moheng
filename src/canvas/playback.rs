//! One libmpv core per selected file. All calls (including drop) are made on
//! the playback worker. Only RGBA pixels and the playback clock cross to wgpu.
use image::RgbaImage;
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    fs::File,
    io::Seek,
    os::fd::AsRawFd,
    ptr::{null, null_mut},
    sync::OnceLock,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct State {
    pub playing: bool,
    pub ended: bool,
    pub muted: bool,
    pub position: f64,
    pub duration: f64,
    pub ready: bool,
    // Sticky once a user seek has actually released a manuscript cue.
    pub manual_seek: bool,
}

// The wall resumes at a fraction of the entire file. Manuscript cues and
// verified session positions are absolute times in the same recording.
#[derive(Clone, Copy)]
pub(super) enum Start {
    Resume(f64),
    Clip {
        start_ms: u64,
        end_ms: Option<u64>,
    },
    Restore {
        position_ms: u64,
        clip: Option<(u64, Option<u64>)>,
    },
}

// Hold the saved clock while paused. Only an explicit command can release it.
// Honor play/pause requests after the initial exact seek has completed.
#[derive(Clone, Copy, Default)]
struct Restore {
    position_ms: u64,
    toggle: bool,
}

impl From<f64> for Start {
    fn from(fraction: f64) -> Self {
        Self::Resume(fraction)
    }
}

fn seconds(ms: u64) -> CString {
    CString::new(format!("{}.{:03}", ms / 1000, ms % 1000)).unwrap()
}

// ABI from mpv/client.h and mpv/render.h. Resolve once and keep the library
// mapped, so the reader does not require libmpv until the first playback.
type Handle = *mut c_void;
type Str = *const c_char;
#[repr(C)]
struct Event {
    kind: c_int,
    error: c_int,
    tag: u64,
    data: Handle,
}
// Stable prefix of mpv_event_end_file.
#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
}
#[repr(C)]
struct Property {
    name: Str,
    format: c_int,
    data: Handle,
}
#[repr(C)]
struct Param(c_int, Handle);
const END: Param = Param(0, null_mut());
const FLAG: c_int = 3;
const DOUBLE: c_int = 5;
struct Api {
    _lib: Library,
    create: unsafe extern "C" fn() -> Handle,
    init: unsafe extern "C" fn(Handle) -> c_int,
    destroy: unsafe extern "C" fn(Handle),
    option: unsafe extern "C" fn(Handle, Str, Str) -> c_int,
    observe: unsafe extern "C" fn(Handle, u64, Str, c_int) -> c_int,
    command: unsafe extern "C" fn(Handle, u64, *const Str) -> c_int,
    wait: unsafe extern "C" fn(Handle, f64) -> *const Event,
    renderer: unsafe extern "C" fn(*mut Handle, Handle, *mut Param) -> c_int,
    update: unsafe extern "C" fn(Handle) -> u64,
    render: unsafe extern "C" fn(Handle, *mut Param) -> c_int,
    free: unsafe extern "C" fn(Handle),
}

impl Api {
    fn load() -> Result<Self, libloading::Error> {
        // SAFETY: These are the public ABI 2 entry points with their C
        // signatures. The library outlives all function pointers.
        unsafe {
            let lib = Library::new("libmpv.so.2")?;
            Ok(Self {
                create: *lib.get(b"mpv_create")?,
                init: *lib.get(b"mpv_initialize")?,
                destroy: *lib.get(b"mpv_terminate_destroy")?,
                option: *lib.get(b"mpv_set_option_string")?,
                observe: *lib.get(b"mpv_observe_property")?,
                command: *lib.get(b"mpv_command_async")?,
                wait: *lib.get(b"mpv_wait_event")?,
                renderer: *lib.get(b"mpv_render_context_create")?,
                update: *lib.get(b"mpv_render_context_update")?,
                render: *lib.get(b"mpv_render_context_render")?,
                free: *lib.get(b"mpv_render_context_free")?,
                _lib: lib,
            })
        }
    }
}

pub(super) struct Player {
    api: &'static Api,
    core: Handle,
    renderer: Handle,
    // fd:// borrows this descriptor. Do not reopen a path during playback.
    file: File,
    state: State,
    clip: Option<(u64, Option<u64>)>,
    restore: Option<Restore>,
    paused: bool,
    eof: bool,
    display: [f64; 2],
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: Sole owner. Free the renderer before stopping the core.
        // mpv_terminate_destroy waits for the demuxer before file is closed.
        unsafe {
            if !self.renderer.is_null() {
                (self.api.free)(self.renderer);
            }
            (self.api.destroy)(self.core);
        }
    }
}

impl Player {
    #[cfg(test)]
    pub(super) fn new(file: File, video: bool) -> Result<Self, String> {
        Self::new_at(file, video, 0., false)
    }

    pub(super) fn new_at(
        mut file: File,
        video: bool,
        from: impl Into<Start>,
        muted: bool,
    ) -> Result<Self, String> {
        let start = from.into();
        let (clip, restore) = match start {
            Start::Resume(_) => (None, None),
            Start::Clip { start_ms, end_ms } => (Some((start_ms, end_ms)), None),
            Start::Restore { position_ms, clip } => (
                clip,
                Some(Restore {
                    position_ms,
                    ..Restore::default()
                }),
            ),
        };
        if let Some((begin, end)) = clip {
            if end.is_some_and(|end| end <= begin) {
                return Err("片段结束时码必须晚于起点".into());
            }
            if let Some(saved) = restore
                && (saved.position_ms < begin || end.is_some_and(|end| saved.position_ms > end))
            {
                return Err("保存的播放位置超出片段范围".into());
            }
        }
        if !file.metadata().is_ok_and(|m| m.is_file()) || file.rewind().is_err() {
            return Err("无法读取本地媒体".into());
        }
        static LIB: OnceLock<Result<Api, libloading::Error>> = OnceLock::new();
        let api = LIB
            .get_or_init(Api::load)
            .as_ref()
            .map_err(|_| "无法加载播放组件 libmpv.so.2")?;
        // SAFETY: The returned core is uniquely owned by the Player on success.
        let core = unsafe { (api.create)() };
        if core.is_null() {
            return Err("无法创建播放器".into());
        }
        let mut player = Self {
            api,
            core,
            renderer: null_mut(),
            file,
            state: State {
                position: restore.map_or(0., |r| r.position_ms as f64 / 1000.),
                muted,
                ..State::default()
            },
            clip,
            restore,
            paused: restore.is_some(),
            eof: false,
            display: [0.; 2],
        };
        // Reject playlists (including HLS, concat and EDL), sidecars, user
        // scripts and nested protocols. The outer stream is already open via
        // mpv's own fd:// protocol; lavf has no reason to open any resource.
        let formats = "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,flac,wav,ogg,mp3,aac,avi";
        let lavf = CString::new(format!(
            "protocol_whitelist=none,format_whitelist=%{}%{formats}",
            formats.len()
        ))
        .unwrap();
        for (name, value) in [
            (c"config", c"no"),
            (c"load-scripts", c"no"),
            (c"ytdl", c"no"),
            (c"autoload-files", c"no"),
            (c"access-references", c"no"),
            (c"ordered-chapters", c"no"),
            (c"resume-playback", c"no"),
            (c"save-position-on-quit", c"no"),
            (c"sid", c"no"),
            (c"mute", if muted { c"yes" } else { c"no" }),
            (c"embeddedfonts", c"no"),
            (c"audio-display", c"no"),
            (c"terminal", c"no"),
            (c"osc", c"no"),
            (c"osd-level", c"0"),
            (c"demuxer", c"lavf"),
            (c"demuxer-lavf-o", lavf.as_c_str()),
            (c"keep-open", c"yes"),
            (c"video-timing-offset", c"0"),
            (c"vo", c"libmpv"),
            (c"vid", if video { c"auto" } else { c"no" }),
        ] {
            player.option(name, value)?;
        }
        // These internal UI scripts differ between libmpv versions. None
        // are needed when the canvas supplies playback controls.
        for script in [
            c"load-auto-profiles",
            c"load-console",
            c"load-stats-overlay",
            c"load-commands",
            c"load-positioning",
            c"load-select",
            c"load-context-menu",
        ] {
            let _ = player.option(script, c"no");
        }
        if cfg!(test) || std::env::var_os("MOHENG_AUDIO_NULL").is_some_and(|s| s == "1") {
            player.option(c"ao", c"null")?;
        }
        // Set pause before initializing the core and opening the file. Sending
        // a pause command after loadfile can leak a short burst of audio.
        if restore.is_some() {
            player.option(c"pause", c"yes")?;
        }
        match start {
            Start::Resume(fraction) if fraction > 0. && fraction < 1. => {
                let percent = CString::new(format!("{:.8}%", fraction * 100.)).unwrap();
                player.option(c"start", &percent)?;
            }
            Start::Resume(_) => {}
            Start::Clip { start_ms, .. }
            | Start::Restore {
                position_ms: start_ms,
                ..
            } => {
                player.option(c"hr-seek", c"yes")?;
                player.option(c"start", &seconds(start_ms))?;
            }
        }
        // The saved position is the first seek, not the cue's replay point.
        // Enforce the original end even for already-buffered audio.
        if let Some((_, Some(end))) = clip {
            player.option(c"end", &seconds(end))?;
        }
        // SAFETY: Only this thread uses the core. Render parameters and
        // option names are live for the duration of the respective calls.
        unsafe {
            if (api.init)(core) < 0 {
                return Err("播放器初始化失败".into());
            }
            if video {
                let mut params = [Param(1, c"sw".as_ptr().cast_mut().cast()), END];
                if (api.renderer)(&mut player.renderer, core, params.as_mut_ptr()) < 0 {
                    return Err("无法在画布中显示视频".into());
                }
            }
            for (name, format) in [
                (c"time-pos", DOUBLE),
                (c"duration", DOUBLE),
                (c"pause", FLAG),
                (c"mute", FLAG),
                (c"eof-reached", FLAG),
                (c"dwidth", DOUBLE),
                (c"dheight", DOUBLE),
            ] {
                if (api.observe)(core, 0, name.as_ptr(), format) < 0 {
                    return Err("无法读取播放状态".into());
                }
            }
        }
        let url = CString::new(format!("fd://{}", player.file.as_raw_fd())).unwrap();
        if !player.command(&[c"loadfile", &url]) {
            return Err("无法打开媒体".into());
        }
        Ok(player)
    }
    fn option(&self, name: &CStr, value: &CStr) -> Result<(), String> {
        // SAFETY: mpv copies the strings. Options are set before initialization.
        if unsafe { (self.api.option)(self.core, name.as_ptr(), value.as_ptr()) } < 0 {
            return Err(format!("播放组件不支持 {}", name.to_string_lossy()));
        }
        Ok(())
    }
    fn command(&self, args: &[&CStr]) -> bool {
        let mut argv: Vec<_> = args.iter().map(|a| a.as_ptr()).collect();
        argv.push(null());
        // SAFETY: mpv takes a copy of the null-terminated argv immediately.
        unsafe { (self.api.command)(self.core, 0, argv.as_ptr()) >= 0 }
    }

    pub(super) fn state(&self) -> State {
        self.state
    }
    pub(super) fn toggle(&mut self) {
        if !self.state.ready
            && let Some(pending) = &mut self.restore
        {
            pending.toggle = !pending.toggle;
            return;
        }
        self.restore = None;
        if self.state.ended {
            if let Some((start_ms, _)) = self.clip {
                self.command(&[c"seek", &seconds(start_ms), c"absolute+exact"]);
            } else {
                self.seek(0.);
            }
            self.command(&[c"set", c"pause", c"no"]);
        } else {
            self.command(&[c"cycle", c"pause"]);
        }
    }
    pub(super) fn mute(&mut self) {
        self.command(&[c"cycle", c"mute"]);
    }
    pub(super) fn seek(&mut self, fraction: f64) {
        if !self.state.ready || !fraction.is_finite() {
            return;
        }
        // A scrub or skip returns to full-file playback. Replay keeps the
        // manuscript boundaries, including its original start.
        if let Some((_, end)) = self.clip.take() {
            if end.is_some() {
                self.command(&[c"set", c"end", c"none"]);
            }
            self.state.manual_seek = true;
        }
        self.restore = None;
        self.state.ended = false;
        self.eof = false;
        let percent = CString::new((fraction.clamp(0., 1.) * 100.).to_string()).unwrap();
        self.command(&[c"seek", &percent, c"absolute-percent+exact"]);
    }

    unsafe fn property(&mut self, p: &Property) {
        // SAFETY: A live MPV_EVENT_PROPERTY_CHANGE supplies the property
        // name and a C int or double for the two requested formats. A missing
        // property uses MPV_FORMAT_NONE, where data must not be dereferenced.
        unsafe {
            let name = CStr::from_ptr(p.name).to_bytes();
            match p.format {
                FLAG => {
                    let flag = *p.data.cast::<c_int>() != 0;
                    match name {
                        b"pause" => self.paused = flag,
                        b"mute" => self.state.muted = flag,
                        b"eof-reached" => self.eof = flag,
                        _ => {}
                    }
                }
                DOUBLE => {
                    let value = *p.data.cast::<f64>();
                    if !value.is_finite() {
                        return;
                    }
                    match name {
                        b"time-pos" => self.state.position = value.max(0.),
                        b"duration" => self.state.duration = value.max(0.),
                        b"dwidth" => self.display[0] = value,
                        b"dheight" => self.display[1] = value,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn poll(&mut self) -> Result<Option<RgbaImage>, String> {
        // Never block on mpv's core thread while using the render API. Property
        // events and async command replies are the only control feedback.
        loop {
            // SAFETY: wait(0) always returns a non-null event valid until
            // the next wait. Only dereference data for its matching event.
            let ev = unsafe { &*(self.api.wait)(self.core, 0.) };
            match ev.kind {
                0 => break,
                1 | 24 => return Err("播放会话已中断".into()),
                5 if ev.error < 0 => return Err("播放操作失败".into()),
                7 => {
                    // keep-open retains normal EOF for replay. Receiving
                    // MPV_EVENT_END_FILE here means the session failed.
                    let code = unsafe { (*ev.data.cast::<EndFile>()).error };
                    return Err(match code {
                        -14 => "无法打开音频设备",
                        -15 => "无法显示视频画面",
                        _ => "媒体损坏或格式不支持",
                    }
                    .into());
                }
                21 => self.state.ready = true, // MPV_EVENT_PLAYBACK_RESTART
                22 => unsafe { self.property(&*ev.data.cast::<Property>()) },
                _ => {}
            }
        }
        let mut stop = self.state.duration;
        if let Some((start_ms, end_ms)) = self.clip {
            if stop > 0. && start_ms as f64 >= stop * 1000. {
                return Err("时码起点超出媒体时长，请核对文稿和媒体版本".into());
            }
            if let Some(end) = end_ms {
                let end = end as f64 / 1000.;
                stop = if stop > 0. { stop.min(end) } else { end };
            }
        }
        if let Some(saved) = self.restore {
            // A paused decoder may already have read the last audio packet.
            // Conversely, the final video frame precedes the exclusive end.
            // Use the saved clock for both until the user resumes or scrubs.
            let end_ms = (stop * 1000.).round() as u64;
            if stop > 0. && saved.position_ms > end_ms {
                return Err("保存的播放位置超出媒体时长".into());
            }
            self.state.position = saved.position_ms as f64 / 1000.;
            self.state.playing = false;
            self.state.ended = self.state.ready && stop > 0. && saved.position_ms == end_ms;
            if self.state.ready && saved.toggle {
                self.toggle();
            }
        } else {
            // keep-open pauses at the actual end. A paused seek to 100%
            // can reach the end even without an EOF notification.
            self.state.ended =
                self.paused && (self.eof || (stop > 0. && self.state.position + 0.001 >= stop));
            self.state.playing = self.state.ready && !self.paused && !self.state.ended;
            if self.state.ended && stop > 0. {
                self.state.position = stop;
            }
        }
        // SAFETY: The renderer stays on this thread. Only consume a frame
        // when mpv reports MPV_RENDER_UPDATE_FRAME.
        if self.renderer.is_null() || unsafe { (self.api.update)(self.renderer) } & 1 == 0 {
            return Ok(None);
        }
        self.frame().map(Some)
    }

    fn frame(&self) -> Result<RgbaImage, String> {
        let [w, h] = self.display;
        let scale = (1280. / w).min(720. / h).min(1.);
        let mut size = if w > 0. && h > 0. {
            [
                (w * scale).round().max(1.) as i32,
                (h * scale).round().max(1.) as i32,
            ]
        } else {
            [960, 540]
        };
        let mut stride = size[0] as usize * 4;
        let mut image = RgbaImage::new(size[0] as u32, size[1] as u32);
        let ptr = image.as_mut_ptr();
        if !ptr.cast::<u32>().is_aligned() {
            return Err("视频帧内存未对齐".into());
        }
        let mut params = [
            Param(17, size.as_mut_ptr().cast()),           // SW_SIZE
            Param(18, c"rgb0".as_ptr().cast_mut().cast()), // SW_FORMAT
            Param(19, (&raw mut stride).cast()),           // SW_STRIDE
            Param(20, ptr.cast()),                         // SW_POINTER
            END,
        ];
        // SAFETY: libmpv writes exactly stride * height bytes to this aligned
        // caller-owned buffer, and retains no parameters after returning.
        if unsafe { (self.api.render)(self.renderer, params.as_mut_ptr()) } < 0 {
            return Err("视频帧解码失败".into());
        }
        // The fourth component of rgb0 is padding, not an alpha channel.
        for pixel in image.as_mut().as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        process::Command,
        thread,
        time::{Duration, Instant},
    };

    // No project media or real audio devices are involved. Unlink the
    // fixture before playback so only the caller's descriptor can work.
    fn fixture(name: &str, input: &str) -> File {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(name);
        assert!(
            Command::new("ffmpeg")
                .args([
                    "-nostdin", "-v", "error", "-f", "lavfi", "-i", input, "-threads", "1"
                ])
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        File::open(path).unwrap()
    }

    fn wait_for(player: &mut Player, mut test: impl FnMut(State, Option<RgbaImage>) -> bool) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            let frame = player.poll().unwrap();
            if test(player.state(), frame) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("playback timeout: {:?}", player.state());
    }

    #[test]
    fn restore_rejects_times_outside_the_saved_fragment() {
        for (position_ms, end) in [
            (299, Some(650)),
            (651, Some(650)),
            (300, Some(300)),
            (0, None),
        ] {
            let restore = Start::Restore {
                position_ms,
                clip: Some((300, end)),
            };
            assert!(Player::new_at(tempfile::tempfile().unwrap(), false, restore, false).is_err());
        }
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn restored_audio_holds_then_finishes_the_original_clip_and_seeks_freely() {
        let f = fixture("hold.wav", "anullsrc=d=4");
        let restore = Start::Restore {
            position_ms: 1475,
            clip: Some((1125, Some(1850))),
        };
        let mut p = Player::new_at(f, false, restore, false).unwrap();
        assert!(p.paused);
        // Wait longer than the remaining audio. A post-load pause would
        // allow the core to advance before the application polls it.
        thread::sleep(Duration::from_millis(475));
        wait_for(&mut p, |s, _| {
            assert!(!s.playing && !s.ended);
            s.ready && s.duration == 4.
        });
        assert!(p.paused);
        assert_eq!(p.state().position, 1.475);
        p.toggle();
        wait_for(&mut p, |s, _| {
            s.playing && (1.47..1.8).contains(&s.position)
        });
        wait_for(&mut p, |s, _| s.ended && s.position == 1.85);
        p.toggle();
        wait_for(&mut p, |s, _| {
            s.playing && (1.12..1.43).contains(&s.position)
        });
        assert!(!p.state().manual_seek);
        p.seek(0.7);
        wait_for(&mut p, |s, _| {
            s.playing && s.manual_seek && s.position >= 2.8
        });
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn restored_audio_can_be_paused_again_without_losing_the_clip() {
        let restore = Start::Restore {
            position_ms: 1475,
            clip: Some((1100, Some(2750))),
        };
        let mut p = Player::new_at(
            fixture("near-end.wav", "anullsrc=d=3"),
            false,
            restore,
            false,
        )
        .unwrap();
        wait_for(&mut p, |s, _| s.ready);
        p.toggle();
        wait_for(&mut p, |s, _| s.playing && s.position > 1.53);
        p.toggle();
        wait_for(&mut p, |s, _| !s.playing);
        assert!(!p.state().ended);
        assert!((1.53..2.75).contains(&p.state().position));
        p.toggle();
        wait_for(&mut p, |s, _| s.playing && s.position > 1.53);
        wait_for(&mut p, |s, _| s.ended && s.position == 2.75);
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn restored_video_shows_selected_frame_and_replays_an_ended_cut() {
        let sample = || {
            fixture(
                "hold.mp4",
                "color=red:s=96x64:r=25:d=1[a];color=blue:s=96x64:r=25:d=1[b];color=green:s=96x64:r=25:d=1[c];[a][b][c]concat=n=3:v=1:a=0",
            )
        };
        for (position_ms, ended) in [(1480, false), (2000, true)] {
            let restore = Start::Restore {
                position_ms,
                clip: Some((1200, Some(2000))),
            };
            let mut p = Player::new_at(sample(), true, restore, true).unwrap();
            wait_for(&mut p, |s, frame| {
                assert!(!s.playing);
                s.ready && frame.is_some_and(|image| image.get_pixel(10, 10)[2] > 180)
            });
            thread::sleep(Duration::from_millis(140));
            p.poll().unwrap();
            assert!(p.paused && p.state().muted);
            assert_eq!(p.state().ended, ended);
            assert_eq!(p.state().position, position_ms as f64 / 1000.);
            p.toggle();
            let start = if ended { 1.2 } else { 1.48 };
            wait_for(&mut p, |s, _| {
                s.playing && (start - 0.01..start + 0.23).contains(&s.position)
            });
            wait_for(&mut p, |s, _| s.ended && s.position == 2.);
        }
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn restore_defers_toggle_but_keeps_clip_on_unready_seek() {
        let sample = || fixture("resume.wav", "anullsrc=d=3");
        let restore = Start::Restore {
            position_ms: 1500,
            clip: Some((940, Some(1500))),
        };
        let mut p = Player::new_at(sample(), false, restore, false).unwrap();
        p.toggle();
        wait_for(&mut p, |s, _| {
            s.playing && (0.93..1.3).contains(&s.position)
        });
        wait_for(&mut p, |s, _| s.ended && s.position == 1.5);
        drop(p);
        let mut p = Player::new_at(sample(), false, restore, false).unwrap();
        p.toggle();
        p.toggle();
        p.seek(0.15);
        wait_for(&mut p, |s, _| {
            assert!(!s.playing && !s.manual_seek);
            s.ready && s.ended && s.position == 1.5
        });
        p.seek(f64::NAN);
        assert!(!p.state().manual_seek);
        p.seek(0.70);
        wait_for(&mut p, |s, _| {
            assert!(!s.playing && s.manual_seek);
            s.ready && (s.position - 2.1).abs() < 0.05
        });
        p.toggle();
        wait_for(&mut p, |s, _| s.playing && s.position > 2.2);
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn restored_whole_file_and_point_cue_replay_from_different_starts() {
        for (clip, begin) in [(None, 0.), (Some((650, None)), 0.65)] {
            let restore = Start::Restore {
                position_ms: 2000,
                clip,
            };
            let mut p =
                Player::new_at(fixture("end.wav", "anullsrc=d=2"), false, restore, false).unwrap();
            wait_for(&mut p, |s, _| {
                s.ready && s.ended && !s.playing && s.position == 2.
            });
            p.toggle();
            wait_for(&mut p, |s, _| {
                s.playing && (begin..begin + 0.3).contains(&s.position)
            });
            assert!(!p.state().manual_seek);
            p.seek(0.2);
            assert_eq!(p.state().manual_seek, clip.is_some());
        }
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn audio_resume_pause_mute_seek_and_replay() {
        let f = fixture("tone.wav", "sine=frequency=440:duration=4");
        let mut p = Player::new_at(f, false, 0.5, false).unwrap();
        wait_for(&mut p, |s, frame| {
            assert!(frame.is_none());
            s.playing && s.duration == 4. && s.position > 0.
        });
        assert!(p.state().position >= 1.99);
        p.toggle();
        p.mute();
        wait_for(&mut p, |s, _| !s.playing && s.muted);
        p.seek(0.25);
        wait_for(&mut p, |s, _| !s.playing && (s.position - 1.).abs() < 0.05);
        p.seek(0.93);
        p.toggle();
        wait_for(&mut p, |s, _| s.ended && !s.playing);
        p.toggle();
        wait_for(&mut p, |s, _| s.playing && s.position < 1.);
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn exact_audio_range_holds_replays_and_releases_on_scrub() {
        let f = fixture("sample.flac", "anullsrc=d=4");
        let clip = Start::Clip {
            start_ms: 1215,
            end_ms: Some(1715),
        };
        let mut p = Player::new_at(f, false, clip, false).unwrap();
        wait_for(&mut p, |s, _| s.playing && s.position > 0.);
        assert!((1.21..1.5).contains(&p.state().position));
        p.toggle();
        wait_for(&mut p, |s, _| !s.playing && !s.ended);
        p.toggle();
        wait_for(&mut p, |s, _| s.ended && !s.playing);
        assert_eq!(p.state().duration, 4.);
        assert_eq!(p.state().position, 1.715);
        p.toggle();
        wait_for(&mut p, |s, _| {
            s.playing && (1.21..1.5).contains(&s.position)
        });
        wait_for(&mut p, |s, _| s.ended);
        assert_eq!(p.state().position, 1.715);
        p.seek(0.75);
        wait_for(&mut p, |s, _| !s.ended && (s.position - 3.).abs() < 0.03);
        p.toggle();
        wait_for(&mut p, |s, _| s.playing && s.position > 3.10);
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn video_starts_after_the_cut_and_holds_the_selected_frame() {
        let f = fixture(
            "cut.mp4",
            "color=red:s=96x64:r=25:d=1[a];color=blue:s=96x64:r=25:d=1[b];color=green:s=96x64:r=25:d=1[c];[a][b][c]concat=n=3:v=1:a=0",
        );
        let mut p = Player::new_at(
            f,
            true,
            Start::Clip {
                start_ms: 1240,
                end_ms: Some(1620),
            },
            true,
        )
        .unwrap();
        wait_for(&mut p, |s, frame| {
            s.playing
                && (1.23..1.62).contains(&s.position)
                && frame.is_some_and(|image| image.get_pixel(10, 10)[2] > 180)
        });
        wait_for(&mut p, |s, frame| {
            if let Some(image) = frame {
                assert!(image.get_pixel(10, 10)[2] > 180);
            }
            s.ended
        });
        assert_eq!(p.state().duration, 3.);
        assert_eq!(p.state().position, 1.62);
        p.toggle();
        wait_for(&mut p, |s, _| {
            s.playing && (1.23..1.55).contains(&s.position)
        });
        p.seek(0.10);
        wait_for(&mut p, |s, frame| {
            s.playing
                && s.position < 1.0
                && frame.is_some_and(|image| image.get_pixel(10, 10)[0] > 180)
        });
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn point_cues_play_to_eof_and_invalid_starts_fail_closed() {
        let point = |start_ms| Start::Clip {
            start_ms,
            end_ms: None,
        };
        let fixture = || fixture("short.wav", "anullsrc=d=1");
        let mut p = Player::new_at(fixture(), false, point(775), false).unwrap();
        wait_for(&mut p, |s, _| s.playing && s.position >= 0.77);
        wait_for(&mut p, |s, _| s.ended && s.position == 1.);
        for start in [1000, 2000] {
            let mut p = Player::new_at(fixture(), false, point(start), false).unwrap();
            let before = Instant::now();
            while p.poll().is_ok() {
                assert!(!p.state().playing && before.elapsed() < Duration::from_secs(2));
                thread::sleep(Duration::from_millis(10));
            }
        }
        let backwards = Start::Clip {
            start_ms: 100,
            end_ms: Some(99),
        };
        assert!(Player::new_at(fixture(), false, backwards, false).is_err());
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn native_surface_receives_opaque_frames_with_the_movie_aspect_ratio() {
        let f = fixture("pattern.mp4", "testsrc2=size=192x120:rate=24:duration=2");
        let mut p = Player::new(f, true).unwrap();
        let mut first = None;
        wait_for(&mut p, |s, frame| {
            let Some(frame) = frame else {
                return false;
            };
            if !s.ready || frame.dimensions() != (192, 120) {
                return false;
            }
            assert!(frame.pixels().all(|px| px[3] == 255));
            if let Some(ref prev) = first {
                return prev != &frame;
            }
            first = Some(frame);
            false
        });
    }

    #[test]
    #[ignore = "needs libmpv.so.2 and ffmpeg"]
    fn rejects_broken_files_and_playlists() {
        // A playable destination ensures missing targets cannot make this
        // test pass if automatic playlist following is accidentally enabled.
        let other = fixture("other.wav", "sine=frequency=440:duration=2");
        let target = format!("/proc/self/fd/{}", other.as_raw_fd());
        for text in [
            String::from("broken record"),
            format!("#EXTM3U\n#EXTINF:2\n{target}\n"),
            format!("ffconcat version 1.0\nfile {target}\n"),
            format!("# mpv EDL v0\n{target}\n"),
        ] {
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(text.as_bytes()).unwrap();
            let mut p = Player::new(file, false).unwrap();
            let start = Instant::now();
            while p.poll().is_ok() {
                assert!(!p.state().ready && start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}
