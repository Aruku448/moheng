//! Static artwork from the already verified media file. Never start a player,
//! search neighbouring paths, or treat an ordinary video track as album art.
use super::{MediaKind, Picture, premultiply};
use image::RgbaImage;
use rustix::fs::{MemfdFlags, memfd_create};
use std::{
    fs::File,
    io::{Read, Seek},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const FORMATS: &str = "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,flac,wav,ogg,mp3,aac,avi";

pub(super) fn extract(file: File, kind: MediaKind, side: u32) -> Option<Picture> {
    let (stream, count) = match kind {
        MediaKind::Video => ("0:V:0", 6),
        MediaKind::Audio => ("0:v:disp:attached_pic:0", 1),
        MediaKind::Image => return None,
    };
    if !(1..=1536).contains(&side) {
        return None;
    }
    // PAM preserves the actual aspect ratio and alpha without another codec.
    let limit = (u64::from(side).pow(2) * 4 + 128) * count;
    let filter = format!(
        "select=key,scale=w='min(iw,{side})':h='min(ih,{side})':force_original_aspect_ratio=decrease:reset_sar=1,format=rgba"
    );
    let bytes = decode(file, limit, &["-skip_frame", "nokey"], |cmd| {
        cmd.args(["-map", stream, "-an", "-sn", "-dn", "-t", "60"])
            .args(["-frames:v", &count.to_string(), "-fps_mode", "passthrough"])
            .args(["-vf", &filter, "-c:v", "pam", "-f", "image2pipe"]);
    })?;
    best_frame(&bytes, side).map(premultiply)
}

/// Audio without embedded art. Use equal time bins over the available
/// interval, normalised to its loudest peak. Silence stays silent.
pub(super) fn peaks(file: File) -> Option<Vec<f32>> {
    const BINS: usize = 96;
    let pcm = decode(file, 30 * 16_000 * 2, &["-xerror"], |cmd| {
        cmd.args(["-map", "0:a:0", "-vn", "-sn", "-dn", "-t", "30"])
            .args(["-ac", "1", "-ar", "16000"])
            .args(["-c:a", "pcm_s16le", "-f", "s16le"]);
    })?;
    if pcm.is_empty() || !pcm.len().is_multiple_of(2) {
        return None;
    }
    let mut bins = vec![0.0_f32; BINS];
    let mut maximum = 1.0_f32;
    for (i, pair) in pcm.as_chunks::<2>().0.iter().enumerate() {
        let value = f32::from(i16::from_le_bytes([pair[0], pair[1]])).abs();
        let bin = &mut bins[i * BINS / (pcm.len() / 2)];
        *bin = bin.max(value);
        maximum = maximum.max(value);
    }
    for bin in &mut bins {
        *bin /= maximum;
    }
    Some(bins)
}

// fd: on a regular stdin is seekable (e.g. MP4 with the index at EOF).
// Restrict both protocols and demuxers before probing the input.
fn decode(
    mut file: File,
    limit: u64,
    input_options: &[&str],
    configure_output: impl FnOnce(&mut Command),
) -> Option<Vec<u8>> {
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    file.rewind().ok()?;
    let mut output = File::from(memfd_create("moheng-poster", MemfdFlags::CLOEXEC).ok()?);
    let mut cmd = Command::new("ffmpeg");
    cmd.env_clear()
        .args(["-v", "error", "-nostdin", "-cpucount", "2"])
        .args(["-max_alloc", "67108864", "-max_pixels", "32000000"])
        .args(["-protocol_whitelist", "fd", "-format_whitelist", FORMATS])
        .args(input_options)
        .args(["-threads", "1", "-i", "fd:", "-filter_threads", "1"]);
    configure_output(&mut cmd);
    cmd.args(["-threads", "1", "pipe:1"])
        .stdin(file)
        .stdout(output.try_clone().ok()?)
        .stderr(Stdio::null());
    // SAFETY: only adjust this child's kernel settings between fork
    // and exec. No locks, allocations or shared process state in the callback.
    unsafe {
        cmd.pre_exec(move || {
            // The GUI may close while the worker is waiting on a decoder.
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            for (resource, bound) in [
                (libc::RLIMIT_AS, 768 << 20),
                (libc::RLIMIT_FSIZE, limit),
                (libc::RLIMIT_CPU, 4),
                (libc::RLIMIT_CORE, 0),
            ] {
                let limits = libc::rlimit {
                    rlim_cur: bound,
                    rlim_max: bound,
                };
                if libc::setrlimit(resource, &limits) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if start.elapsed() < Duration::from_secs(4) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    output.rewind().ok()?;
    let mut bytes = Vec::new();
    output.take(limit).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

// Prefer actual detail and mid-tones over a fade from black. Preserve the
// first frame in a tie, including black when that's all the source contains.
fn score(pixels: &[u8]) -> u64 {
    let mut bins = [0u64; 16];
    for p in pixels.as_chunks::<4>().0.iter().step_by(7) {
        let y = (3 * p[0] as usize + 6 * p[1] as usize + p[2] as usize) / 10;
        bins[y / 16] += 1;
    }
    let n = bins.iter().sum::<u64>();
    let detail = n * n - bins.iter().map(|x| x * x).sum::<u64>();
    let visible = n - bins[0] - bins[15];
    1000 * (detail + visible * n) / (n * n)
}

fn best_frame(mut data: &[u8], side: u32) -> Option<RgbaImage> {
    let mut best: Option<(u64, u32, u32, &[u8])> = None;
    while !data.is_empty() {
        let mut lines = data.splitn(8, |&b| b == b'\n');
        let dimension = |line: &[u8], prefix: &[u8]| {
            std::str::from_utf8(line.strip_prefix(prefix)?)
                .ok()?
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=side).contains(n))
        };
        if lines.next()? != b"P7" {
            return None;
        }
        let w = dimension(lines.next()?, b"WIDTH ")?;
        let h = dimension(lines.next()?, b"HEIGHT ")?;
        for expected in ["DEPTH 4", "MAXVAL 255", "TUPLTYPE RGB_ALPHA", "ENDHDR"] {
            if lines.next()? != expected.as_bytes() {
                return None;
            }
        }
        let (pixels, rest) = lines.next()?.split_at_checked((w * h * 4) as usize)?;
        let quality = score(pixels);
        if best.is_none_or(|(previous, ..)| quality > previous) {
            best = Some((quality, w, h, pixels));
        }
        data = rest;
    }
    let (_, w, h, pixels) = best?;
    RgbaImage::from_raw(w, h, pixels.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_malformed_and_oversized_frames() {
        let header = b"P7\nWIDTH 40\nHEIGHT 20\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n";
        let mut bytes = header.to_vec();
        bytes.extend_from_slice(&[0; 40 * 20 * 4]);
        assert!(best_frame(&bytes, 40).is_some());
        assert!(best_frame(&bytes, 39).is_none());
        bytes.pop();
        assert!(best_frame(&bytes, 40).is_none());
        assert!(best_frame(b"", 40).is_none());
    }

    #[test]
    #[ignore = "needs ffmpeg"]
    fn video_uses_keyframes_beyond_black_intro_and_never_counts_as_album_art() {
        let dir = tempfile::tempdir().unwrap();
        let movie = dir.path().join("intro.mp4");
        let intro = "color=black:s=80x40:r=10:d=0.3[a];color=red:s=80x40:r=10:d=0.6[b];\
                     [a][b]concat=n=2:v=1:a=0";
        let generated = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", intro])
            .args(["-c:v", "mpeg4", "-g", "3"])
            .arg(&movie)
            .status()
            .unwrap();
        assert!(generated.success());
        let playlist = dir.path().join("playlist.mp4");
        std::fs::write(
            &playlist,
            format!("ffconcat version 1.0\nfile {}\n", movie.display()),
        )
        .unwrap();
        assert!(extract(File::open(playlist).unwrap(), MediaKind::Video, 64).is_none());
        let file = File::open(&movie).unwrap();
        std::fs::remove_file(&movie).unwrap();
        let pixels = extract(file.try_clone().unwrap(), MediaKind::Video, 64).unwrap();
        assert_eq!(pixels.dimensions(), (64, 32));
        assert!(pixels.get_pixel(1, 1)[0] > 200);
        assert!(peaks(file.try_clone().unwrap()).is_none());
        assert!(extract(file, MediaKind::Audio, 64).is_none());
    }

    #[test]
    #[ignore = "needs ffmpeg"]
    fn only_embedded_artwork_yields_an_audio_poster() {
        let dir = tempfile::tempdir().unwrap();
        let art = dir.path().join("art.png");
        RgbaImage::from_pixel(40, 20, image::Rgba([20, 100, 240, 128]))
            .save(&art)
            .unwrap();
        for ext in ["mp3", "flac", "m4a", "wav"] {
            let path = dir.path().join(format!("track.{ext}"));
            let mut cmd = Command::new("ffmpeg");
            cmd.args(["-v", "error", "-f", "lavfi", "-i", "anullsrc=d=0.1"]);
            if ext != "wav" {
                cmd.arg("-i")
                    .arg(&art)
                    .args(["-map", "0:a", "-map", "1:v", "-c:v", "copy"])
                    .args(["-disposition:v", "attached_pic"]);
            }
            assert!(cmd.arg(&path).status().unwrap().success());
            let file = File::open(path).unwrap();
            let result = extract(file.try_clone().unwrap(), MediaKind::Audio, 64);
            if ext == "wav" {
                assert!(result.is_none());
                assert_eq!(peaks(file).unwrap(), vec![0.; 96]);
            } else {
                let cover = result.unwrap();
                assert_eq!(cover.dimensions(), (40, 20));
                assert_eq!(cover.get_pixel(0, 0).0, [10, 50, 120, 128]);
            }
        }
    }

    #[test]
    #[ignore = "needs ffmpeg"]
    fn waveform_uses_audio_peaks_from_the_first_thirty_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("levels.flac");
        // Three 10-second steps and a louder tail outside the sample.
        let signal =
            "aevalsrc='if(lt(t,10),0,if(lt(t,20),0.25,if(lt(t,30),-0.5,-1)))':s=16000:d=31";
        let generated = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                signal,
                "-sample_fmt",
                "s16",
            ])
            .arg(&track)
            .status()
            .unwrap();
        assert!(generated.success());
        let values = peaks(File::open(track).unwrap()).unwrap();
        assert_eq!(values.len(), 96);
        assert_eq!(&values[..32], &[0.; 32]);
        assert_eq!(&values[32..64], &[0.5; 32]);
        assert_eq!(&values[64..], &[1.; 32]);
    }
}
