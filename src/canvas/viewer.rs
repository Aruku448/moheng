//! One audio/video transport per window. Pictures and poster caches still
//! belong to their canvas. History never keeps a running decoder alive.
mod poster;
mod resume;
use super::playback::{Player, Start, State};
use crate::{
    UserEvent,
    lineage::{Cue, Media, MediaKind, Page, Timeline},
};
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, RgbaImage};
use resume::Memory;
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::BufReader,
    rc::Rc,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    time::{Duration, Instant},
};
use winit::event_loop::EventLoopProxy;

type Proxy = EventLoopProxy<UserEvent>;
type Picture = Arc<RgbaImage>;

pub(super) enum Control {
    Toggle,
    Seek(f64),
    Mute,
}

#[derive(Default, Clone)]
pub(super) struct Display {
    pub state: State,
    pub frame: Option<Picture>,
    pub error: Option<String>,
}

struct Session {
    media: Media,
    origin: Option<Arc<Page>>,
    fragment: Option<String>,
    memory: Memory,
    send: Sender<Control>,
    display: Arc<Mutex<Display>>,
}
impl Session {
    fn snapshot(&self) -> Option<Display> {
        Some(self.display.lock().ok()?.clone())
    }
}

// Only the UI thread changes the transport. A single worker owns the
// descriptor and the libmpv core, even while a reader page replaces Canvas.
#[derive(Default, Clone)]
pub(crate) struct Playback(Rc<RefCell<Option<Session>>>);

impl Playback {
    pub fn stop(&self) {
        // Disconnecting the channel wakes the playback thread even on pause.
        self.0.take();
    }
    pub(super) fn control(&self, op: Control) {
        if let Some(s) = self.0.borrow_mut().as_mut() {
            let _ = s.send.send(op);
        }
    }
    pub(super) fn snapshot(&self) -> Option<Display> {
        self.0.borrow().as_ref()?.snapshot()
    }
    pub(super) fn media(&self) -> Option<Media> {
        Some(self.0.borrow().as_ref()?.media.clone())
    }
    pub(super) fn origin(&self) -> Option<Arc<Page>> {
        self.0.borrow().as_ref()?.origin.clone()
    }
    pub(super) fn fragment(&self) -> Option<String> {
        self.0.borrow().as_ref()?.fragment.clone()
    }
    pub(super) fn cue_in<'a>(&self, book: &'a Timeline) -> Option<&'a Cue> {
        let active = self.0.borrow();
        let s = active.as_ref()?;
        let cue = book.for_fragment(Some(s.fragment.as_deref()?))?;
        cue.targets
            .files
            .iter()
            .any(|m| m.same_recording(&s.media) && m.same_script(&s.media))
            .then_some(cue)
    }
    pub(super) fn token(&self) -> Option<std::sync::Weak<Mutex<Display>>> {
        Some(Arc::downgrade(&self.0.borrow().as_ref()?.display))
    }
    pub(super) fn active(&self) -> bool {
        self.0.borrow().is_some()
    }
}

#[derive(Default)]
pub(super) struct Viewer {
    pub(super) playback: Playback,
    pub(super) page: Option<Arc<Page>>,
    image: Option<Session>,
    thumbs: Option<Thumbnails>,
}

impl Viewer {
    pub fn close_image(&mut self) {
        self.image = None;
    }
    pub fn control(&self, op: Control) {
        self.playback.control(op);
    }
    // The selected work may be entirely different from the one playing.
    // Never put its frame, clock or timecode links on the wrong work.
    pub fn display_for(&self, item: &Media) -> Option<Display> {
        let active = self.playback.0.borrow();
        let s = if item.kind == MediaKind::Image {
            self.image.as_ref()?
        } else {
            active.as_ref()?
        };
        if s.media.same_recording(item) {
            s.snapshot()
        } else {
            None
        }
    }
    pub fn start(&mut self, item: &Media, proxy: &Proxy, muted: bool) {
        if self.display_for(item).is_some_and(|d| d.error.is_none()) {
            return;
        }
        self.begin(item, proxy, Start::Resume(0.), None, muted);
    }
    pub fn start_clip(&mut self, item: &Media, proxy: &Proxy, cue: &Cue) {
        let fragment = cue.focus.fragment.clone();
        if self.playback.0.borrow().as_ref().is_some_and(|s| {
            !s.memory.detached
                && s.fragment == fragment
                && s.media.same_recording(item)
                && s.media.same_script(item)
                && s.snapshot()
                    .is_some_and(|d| d.error.is_none() && !d.state.ended && !d.state.manual_seek)
        }) {
            return;
        }
        self.begin(
            item,
            proxy,
            Start::Clip {
                start_ms: cue.start,
                end_ms: cue.end,
            },
            fragment,
            false,
        );
    }
    fn begin(
        &mut self,
        item: &Media,
        proxy: &Proxy,
        from: Start,
        fragment: Option<String>,
        muted: bool,
    ) {
        let (send, recv) = mpsc::channel();
        let display = Arc::new(Mutex::new(Display::default()));
        let session = Session {
            media: item.clone(),
            origin: self.page.clone(),
            fragment,
            memory: Memory::default(),
            send,
            display: display.clone(),
        };
        self.attach(session);
        let item = item.clone();
        let proxy = proxy.clone();
        std::thread::spawn(move || {
            if let Err(e) = play(item, &display, recv, &proxy, from, muted)
                && let Ok(mut d) = display.lock()
            {
                d.error = Some(e);
                d.state.playing = false;
                let _ = proxy.send_event(UserEvent::MediaReady);
            }
        });
    }
    fn attach(&mut self, session: Session) {
        self.close_image();
        if session.media.kind == MediaKind::Image {
            self.image = Some(session);
        } else {
            self.playback.checkpoint(true);
            self.playback.0.replace(Some(session));
        }
    }
    pub fn poster(&mut self, item: &Media, proxy: &Proxy, large: bool) -> Option<Poster> {
        self.thumbs
            .get_or_insert_with(|| Thumbnails::new(proxy.clone()))
            .get(item, large)
    }
}

fn picture(file: File, side: u32) -> Result<Picture, String> {
    let invalid = "图片损坏或格式暂不支持";
    let large = "图片过大，已跳过预览";
    if file.metadata().map_err(|_| invalid)?.len() > 128 * 1024 * 1024 {
        return Err(large.into());
    }
    let mut reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|_| invalid)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| invalid)?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > 32_000_000
        || decoder.total_bytes() > 160 * 1024 * 1024
    {
        return Err(large.into());
    }
    let orientation = decoder.orientation().map_err(|_| invalid)?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| invalid)?;
    img.apply_orientation(orientation);
    if w.max(h) > side {
        img = img.thumbnail(side, side);
    }
    Ok(premultiply(img.into_rgba8()))
}

fn premultiply(mut pixels: RgbaImage) -> Picture {
    for pixel in pixels.pixels_mut() {
        let a = pixel[3] as u16;
        if a < 255 {
            for value in &mut pixel.0[..3] {
                *value = ((*value as u16 * a + 127) / 255) as u8;
            }
        }
    }
    Arc::new(pixels)
}

fn play(
    item: Media,
    display: &Mutex<Display>,
    recv: Receiver<Control>,
    proxy: &Proxy,
    from: Start,
    muted: bool,
) -> Result<(), String> {
    if item.kind == MediaKind::Image {
        if matches!(from, Start::Clip { .. }) {
            return Err("图片不支持时码播放".into());
        }
        // Rapidly switching large originals must not multiply decoder memory.
        static LARGE_IMAGE: Mutex<()> = Mutex::new(());
        let _guard = LARGE_IMAGE.lock().map_err(|_| "图片预览不可用")?;
        if matches!(recv.try_recv(), Err(TryRecvError::Disconnected)) {
            return Ok(());
        }
        let pixels = picture(item.open()?, 1536)?;
        display.lock().unwrap().frame = Some(pixels);
        let _ = proxy.send_event(UserEvent::MediaReady);
        return Ok(());
    }
    let file = item.open()?;
    // A request can already have been cancelled while checking its descriptor.
    let mut command = match recv.try_recv() {
        Err(TryRecvError::Disconnected) => return Ok(()),
        op => op.ok(),
    };
    let video = item.kind == MediaKind::Video;
    let mut player = Player::new_at(file, video, from, muted)?;
    let started = Instant::now();
    let mut last = started;
    loop {
        let tick = Instant::now();
        if let Some(op) = command.take() {
            match op {
                Control::Toggle => player.toggle(),
                Control::Mute => player.mute(),
                Control::Seek(f) => {
                    player.seek(f.clamp(0., 1.));
                }
            }
        }
        let frame = player.poll()?;
        let state = player.state();
        if !state.ready && started.elapsed() > Duration::from_secs(12) {
            return Err("媒体加载超时".into());
        }
        let playing = state.playing;
        let mut view = display.lock().unwrap();
        let old = &view.state;
        let changed = old.duration != state.duration
            || old.ready != state.ready
            || old.playing != playing
            || old.muted != state.muted
            || old.ended != state.ended
            || old.manual_seek != state.manual_seek
            || frame.is_some()
            || ((old.position - state.position).abs() > 0.001
                && (!playing || last.elapsed() >= Duration::from_millis(100)));
        if changed {
            let clock_changed = old.playing != playing
                || old.ready != state.ready
                || old.ended != state.ended
                || old.muted != state.muted
                || old.duration != state.duration
                || old.position.floor() != state.position.floor();
            view.state = state;
            if let Some(frame) = frame {
                view.frame = Some(Arc::new(frame));
            }
            last = Instant::now();
            if proxy
                .send_event(UserEvent::PlaybackFrame { clock_changed })
                .is_err()
            {
                break;
            }
        }
        drop(view);
        let ms = if video {
            25
        } else if !playing {
            80
        } else {
            45
        };
        match recv.recv_timeout(Duration::from_millis(ms).saturating_sub(tick.elapsed())) {
            Ok(op) => command = Some(op),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    Ok(())
}

// The card, the large cover and the listening view share the same decoded
// frame. Keep only a few large originals, with a longer cache for tiles. A
// cache belongs to one immutable canvas, and is discarded even on refresh.
#[derive(Clone)]
pub(super) struct Poster {
    pub pixels: Picture,
    pub waveform: bool,
}
struct Pair {
    small: Poster,
    large: Option<Picture>,
}
impl Pair {
    fn decode(item: &Media) -> Option<Self> {
        let file = item.open().ok()?;
        let mut waveform = false;
        let full = match item.kind {
            MediaKind::Image => picture(file, 960).ok()?,
            MediaKind::Video => poster::extract(file, item.kind, 960)?,
            MediaKind::Audio => {
                if let Some(cover) = poster::extract(file.try_clone().ok()?, item.kind, 960) {
                    cover
                } else {
                    waveform = true;
                    draw_peaks(&poster::peaks(file)?)
                }
            }
        };
        let (w, h) = full.dimensions();
        let side = w.max(h);
        let pixels = if side <= 256 {
            full.clone()
        } else {
            Arc::new(image::imageops::thumbnail(
                &*full,
                (w * 256 / side).max(1),
                (h * 256 / side).max(1),
            ))
        };
        Some(Self {
            small: Poster { pixels, waveform },
            large: Some(full),
        })
    }
}

// The horizontal axis is time, the vertical extent is the actual peak
// envelope. A silent recording stays flat. No generated or random samples.
fn draw_peaks(peaks: &[f32]) -> Picture {
    const SIDE: u32 = 768;
    Arc::new(RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let t = (x + y) as f32 / (2. * SIDE as f32);
        let a = [25., 25., 56.];
        let b = [80., 46., 89.];
        let u = (x as f32 / SIDE as f32 - 0.08) / 0.84 * peaks.len() as f32;
        let height = y.abs_diff(SIDE / 2);
        let peak = peaks.get(u as usize).copied().unwrap_or(0.);
        let stroke = u >= 0.
            && u < peaks.len() as f32
            && (height <= 1 || (u.fract() < 0.66 && height as f32 <= peak * SIDE as f32 * 0.305));
        let mix = |i: usize| (a[i] + t * (b[i] - a[i])) as u8;
        image::Rgba(if stroke {
            [255, (232. - 96. * t) as u8, (138. + 82. * t) as u8, 255]
        } else {
            [mix(0), mix(1), mix(2), 255]
        })
    }))
}

// One job in flight and at most one waiting. Each completion requests a
// repaint so newly visible works get priority over a long stale scroll queue.
struct Thumbnails {
    _owner: Arc<()>,
    jobs: mpsc::SyncSender<Media>,
    results: Receiver<(String, Option<Pair>)>,
    pending: std::collections::HashSet<String>,
    cache: VecDeque<(String, Option<Pair>)>,
}
impl Thumbnails {
    fn new(proxy: Proxy) -> Self {
        let (jobs, receive) = mpsc::sync_channel::<Media>(1);
        let (send, results) = mpsc::channel();
        let owner = Arc::new(());
        let active = Arc::downgrade(&owner);
        std::thread::spawn(move || {
            // Navigating rapidly across canvases must not create a decoder
            // per obsolete page. Discard old requests before opening a file.
            static DECODER: Mutex<()> = Mutex::new(());
            while let Ok(item) = receive.recv() {
                let Ok(guard) = DECODER.lock() else { break };
                if active.strong_count() == 0 {
                    break;
                }
                let pair = Pair::decode(&item);
                drop(guard);
                if send.send((item.file_id, pair)).is_err()
                    || proxy.send_event(UserEvent::MediaReady).is_err()
                {
                    break;
                }
            }
        });
        Self {
            _owner: owner,
            jobs,
            results,
            pending: Default::default(),
            cache: Default::default(),
        }
    }
    fn get(&mut self, item: &Media, large: bool) -> Option<Poster> {
        while let Ok((id, pair)) = self.results.try_recv() {
            self.pending.remove(&id);
            self.cache.retain(|(k, _)| k != &id);
            self.cache.push_front((id, pair));
            self.cache.truncate(64);
            for (_, pair) in self.cache.iter_mut().skip(5) {
                if let Some(pair) = pair {
                    pair.large = None;
                }
            }
        }
        let mut interim = None;
        if let Some(at) = self.cache.iter().position(|(id, _)| id == &item.file_id) {
            let entry = self.cache.get(at)?.1.as_ref()?;
            if !large {
                return Some(entry.small.clone());
            }
            if let Some(full) = &entry.large {
                let poster = Poster {
                    pixels: full.clone(),
                    waveform: entry.small.waveform,
                };
                let hot = self.cache.remove(at)?;
                self.cache.push_front(hot);
                return Some(poster);
            }
            interim = Some(entry.small.clone());
        }
        if !self.pending.contains(&item.file_id) && self.jobs.try_send(item.clone()).is_ok() {
            self.pending.insert(item.file_id.clone());
        }
        interim
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, Write};
    fn test_session(media: &Media, position: f64) -> (Session, Receiver<Control>) {
        let (send, recv) = mpsc::channel();
        let display = Arc::new(Mutex::new(Display {
            state: State {
                ready: true,
                playing: true,
                position,
                ..State::default()
            },
            ..Display::default()
        }));
        (
            Session {
                media: media.clone(),
                origin: None,
                fragment: None,
                memory: Memory::default(),
                send,
                display,
            },
            recv,
        )
    }

    #[test]
    fn gallery_image_reader_and_history_share_one_transport_until_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Works");
        std::fs::create_dir(&root).unwrap();
        for name in ["a.wav", "b.mp4", "cover.png"] {
            std::fs::write(root.join(name), "test").unwrap();
        }
        let map = crate::lineage::test_overview(dir.path(), &[root.display().to_string()], "Works");
        let media = |kind| map.media.iter().find(|m| m.kind == kind).unwrap();
        let (song, receiver) = test_session(media(MediaKind::Audio), 12.75);
        let mut wall = Viewer::default();
        wall.attach(song);
        let player = wall.playback.clone();
        let token = player.token().unwrap();
        let (image, reader) = test_session(media(MediaKind::Image), 0.);
        wall.attach(image);
        assert!(wall.display_for(media(MediaKind::Image)).is_some());
        assert!(wall.display_for(media(MediaKind::Video)).is_none());
        assert_eq!(
            wall.display_for(media(MediaKind::Audio))
                .unwrap()
                .state
                .position,
            12.75
        );
        wall.close_image();
        assert!(matches!(reader.try_recv(), Err(TryRecvError::Disconnected)));
        drop(wall);
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
        player.control(Control::Toggle);
        assert!(matches!(receiver.try_recv(), Ok(Control::Toggle)));
        let restored = Viewer {
            playback: player.clone(),
            ..Viewer::default()
        };
        assert!(token.ptr_eq(&restored.playback.token().unwrap()));
        assert_eq!(
            restored
                .display_for(media(MediaKind::Audio))
                .unwrap()
                .state
                .position,
            12.75
        );
        player.stop();
        assert!(matches!(
            receiver.try_recv(),
            Err(TryRecvError::Disconnected)
        ));
        assert!(!restored.playback.active());
        assert!(token.upgrade().is_none());
    }

    #[test]
    fn an_unready_or_failed_decoder_cannot_overwrite_progress_and_stop_is_explicit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Edit");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.wav"), "original").unwrap();
        let map = crate::lineage::test_overview(tmp.path(), &[root.display().to_string()], "Edit");
        let slot = map.position.as_ref().unwrap().playback();
        let (first, _rx) = test_session(&map.media[0], 16.345);
        let mut viewer = Viewer::default();
        viewer.attach(first);
        let player = viewer.playback.clone();
        player.checkpoint(true);
        let before = slot.read().unwrap();
        let (next, _rx2) = test_session(&map.media[0], 0.);
        let display = next.display.clone();
        display.lock().unwrap().state.ready = false;
        viewer.attach(next);
        player.checkpoint(true);
        assert_eq!(slot.read().unwrap(), before);
        {
            let mut view = display.lock().unwrap();
            view.state.ready = true;
            view.error = Some("unavailable".into());
        }
        player.checkpoint(true);
        assert_eq!(slot.read().unwrap(), before);
        {
            let mut view = display.lock().unwrap();
            view.error = None;
            view.state.position = 20.001;
        }
        player.checkpoint(false);
        let playing = slot.read().unwrap();
        assert_ne!(playing, before);
        display.lock().unwrap().state.position = 20.567;
        player.checkpoint(false);
        assert_eq!(slot.read().unwrap(), playing);
        display.lock().unwrap().state.playing = false;
        player.checkpoint(false);
        let paused = slot.read().unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&paused).unwrap()["position_ms"],
            20567
        );
        player.forget_and_stop();
        player.checkpoint(true);
        assert!(slot.read().is_none() && !player.active());
    }

    #[test]
    fn a_new_edit_cannot_inherit_the_previous_decoder_clock() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Works");
        std::fs::create_dir(&root).unwrap();
        let file = root.join("cut.mp4");
        std::fs::write(&file, "first").unwrap();
        let read =
            || crate::lineage::test_overview(dir.path(), &[root.display().to_string()], "Works");
        let old = read();
        let (movie, _) = test_session(&old.media[0], 23.5);
        let mut player = Viewer::default();
        player.attach(movie);
        assert!(player.display_for(&read().media[0]).is_some());
        std::fs::write(file, "new cut").unwrap();
        let new = read();
        assert!(player.display_for(&new.media[0]).is_none());
        assert_eq!(
            player.display_for(&old.media[0]).unwrap().state.position,
            23.5
        );
    }

    #[test]
    fn thumbnail_has_bounded_dimensions_and_premultiplied_alpha() {
        let mut file = tempfile::tempfile().unwrap();
        let img = RgbaImage::from_pixel(500, 250, image::Rgba([200, 100, 50, 128]));
        img.write_to(&mut file, image::ImageFormat::Png).unwrap();
        file.rewind().unwrap();
        let out = picture(file, 100).unwrap();
        assert_eq!(out.dimensions(), (100, 50));
        assert_eq!(out.get_pixel(1, 1).0, [100, 50, 25, 128]);
    }
    #[test]
    fn poster_and_thumbnail_come_from_the_verified_image_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Sun");
        std::fs::create_dir(&root).unwrap();
        let path = root.join("photo.png");
        let pixel = image::Rgba([255, 80, 60, 255]);
        RgbaImage::from_pixel(1000, 500, pixel).save(&path).unwrap();
        let map = crate::lineage::test_overview(dir.path(), &[root.display().to_string()], "Sun");
        let media = &map.media[0];
        let cover = Pair::decode(media).unwrap();
        let full = cover.large.unwrap();
        assert_eq!(full.dimensions(), (960, 480));
        assert_eq!(cover.small.pixels.dimensions(), (256, 128));
        assert_eq!(*cover.small.pixels.get_pixel(100, 100), pixel);
        assert!(!cover.small.waveform);
        RgbaImage::new(5, 4).save(&path).unwrap();
        assert!(Pair::decode(media).is_none());
    }
    #[test]
    #[ignore = "requires ffmpeg"]
    fn a_coverless_audio_file_gets_its_own_envelope() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Clips");
        std::fs::create_dir(&root).unwrap();
        assert!(
            std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", "anullsrc=d=0.5"])
                .arg(root.join("silent.wav"))
                .status()
                .unwrap()
                .success()
        );
        let map = crate::lineage::test_overview(tmp.path(), &[root.display().to_string()], "Clips");
        let result = Pair::decode(&map.media[0]).unwrap();
        assert!(result.small.waveform);
        let img = result.large.unwrap();
        assert_eq!(img.get_pixel(220, 384)[0], 255);
        assert!(img.get_pixel(220, 380)[0] < 100);
    }

    #[test]
    fn broken_image_is_not_a_preview() {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"not an image").unwrap();
        file.rewind().unwrap();
        assert!(picture(file, 100).is_err());
    }
}
