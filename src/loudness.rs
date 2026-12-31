//! Even volume: one gain per track, from its ReplayGain tag or a BS.1770 measurement.
//! The audio files are only read. Measurements are kept in `loudness.json`.
use crate::vorbis::{self, Vorbis};
use ebur128::{Channel, EbuR128, Mode};
use rodio::{Decoder, Source};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{channel, Receiver, Sender},
        Arc,
    },
    time::UNIX_EPOCH,
};

const TARGET_LUFS: f32 = -18.;
// Raising a track stops here. Lowering one is never limited.
const CEILING_DB: f32 = -1.;
// Raise this when measuring changes, so that stored values are not used any more.
// 2: loop tails count as they are heard over ten minutes.
const VERSION: u32 = 2;
const MAX_TRACKS: usize = 5000;

/// The gain factor for a change in dB. `peak` is linear, 1 being full scale.
fn factor(db: f32, peak: f32) -> f32 {
    let room = (CEILING_DB - 20. * peak.log10()).max(0.);
    10f32.powf(db.min(room) / 20.)
}

/// Tells whether a file is still the one that was measured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stamp {
    size: u64,
    /// Nanoseconds since 1970.
    modified: i64,
}
impl Stamp {
    pub fn of(path: &Path) -> Self {
        let Ok(meta) = path.metadata() else {
            return Self::default();
        };
        let time = meta.modified().unwrap_or(UNIX_EPOCH);
        let modified = match time.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i64,
            Err(e) => -(e.duration().as_nanos() as i64),
        };
        Self {
            size: meta.len(),
            modified,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Measured {
    /// None for silence.
    lufs: Option<f32>,
    peak: f32,
}

// ---- loudness.json

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Track {
    path: String,
    #[serde(flatten)]
    stamp: Stamp,
    #[serde(flatten)]
    measured: Measured,
}
#[derive(Serialize, Deserialize)]
struct Store {
    version: u32,
    tracks: Vec<Track>,
}
/// Anything unreadable counts as empty, so the tracks are measured again.
fn load(store: &Path) -> Vec<Track> {
    let Ok(bytes) = fs::read(store) else {
        return vec![];
    };
    let mut tracks = match serde_json::from_slice::<Store>(&bytes) {
        Ok(s) if s.version == VERSION => s.tracks,
        _ => return vec![],
    };
    tracks.retain(|t| {
        (0. ..=1.).contains(&t.measured.peak)
            && t.measured.lufs.is_none_or(|l| (-70. ..=10.).contains(&l))
    });
    tracks
}
/// `sweep` also drops deleted files, but only from the new track's own folder: that one is
/// known to be reachable, while others may be on a disk that is not connected.
fn save(store: &Path, new: Track, sweep: bool) -> io::Result<()> {
    let mut tracks = load(store);
    tracks.retain(|t| t.path != new.path);
    if sweep {
        let folder = Path::new(&new.path).parent();
        let gone: Vec<bool> = tracks
            .iter()
            .map(|t| Path::new(&t.path).parent() == folder && !Path::new(&t.path).exists())
            .collect();
        // The disk may have been pulled out meanwhile.
        if Path::new(&new.path).exists() {
            let mut gone = gone.into_iter();
            tracks.retain(|_| !gone.next().unwrap());
        }
    }
    tracks.push(new);
    let extra = tracks.len().saturating_sub(MAX_TRACKS);
    tracks.drain(..extra);
    fs::create_dir_all(store.parent().unwrap())?;
    let tmp = store.with_extension(format!("{}.tmp", std::process::id()));
    let write = || {
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec(&Store {
            version: VERSION,
            tracks,
        })?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, store)
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

// ---- REPLAYGAIN_TRACK_GAIN

const TAG: &str = "REPLAYGAIN_TRACK_GAIN";

fn parse_gain(text: &str) -> Option<f32> {
    let text = text.trim();
    let number = match text
        .len()
        .checked_sub(2)
        .and_then(|n| text.split_at_checked(n))
    {
        Some((n, unit)) if unit.eq_ignore_ascii_case("dB") => n.trim_end(),
        _ => text,
    };
    // ReplayGain itself cannot store more than 51 dB.
    number.parse().ok().filter(|db: &f32| db.abs() <= 51.)
}
fn tag_gain(path: &Path) -> Option<f32> {
    let ext = path.extension()?;
    if ext.eq_ignore_ascii_case("ogg") {
        return vorbis::comments(path)?
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(TAG))
            .find_map(|(_, v)| parse_gain(v));
    }
    if ext.eq_ignore_ascii_case("mp3") {
        return id3_gain(BufReader::new(File::open(path).ok()?));
    }
    None
}
/// Undoes ID3 unsynchronisation, which puts a zero after every 0xFF.
struct Resync<R> {
    source: R,
    after_ff: bool,
}
impl<R: Read> Read for Resync<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        let mut byte = [0];
        while n < buf.len() && self.source.read(&mut byte)? == 1 {
            if !(self.after_ff && byte[0] == 0) {
                buf[n] = byte[0];
                n += 1;
            }
            self.after_ff = byte[0] == 0xff;
        }
        Ok(n)
    }
}
fn id3_gain(mut file: impl Read) -> Option<f32> {
    let synchsafe = |b: &[u8]| b.iter().fold(0u64, |n, &b| n << 7 | (b & 127) as u64);
    let plain = |b: &[u8]| b.iter().fold(0u64, |n, &b| n << 8 | b as u64);
    let skip = |r: &mut dyn Read, n| io::copy(&mut r.take(n), &mut io::sink()).ok();
    let mut head = [0; 10];
    file.read_exact(&mut head).ok()?;
    let (version, flags) = (head[3], head[5]);
    if &head[..3] != b"ID3" || !(2..=4).contains(&version) {
        return None;
    }
    let body = file.take(synchsafe(&head[6..]));
    // Up to v2.3 the whole tag is unsynchronised, in v2.4 each frame is.
    let mut body: Box<dyn Read> = if flags & 0x80 != 0 && version < 4 {
        Box::new(Resync {
            source: body,
            after_ff: false,
        })
    } else {
        Box::new(body)
    };
    if flags & 0x40 != 0 && version > 2 {
        let mut size = [0; 4];
        body.read_exact(&mut size).ok()?;
        let rest = if version == 4 {
            synchsafe(&size).checked_sub(4)?
        } else {
            plain(&size)
        };
        skip(&mut body, rest)?;
    }
    let (name, header) = if version == 2 { (3, 6) } else { (4, 10) };
    loop {
        let mut head = [0; 10];
        body.read_exact(&mut head[..header]).ok()?;
        if head[0] == 0 {
            return None;
        }
        let size = match version {
            2 => plain(&head[3..6]),
            3 => plain(&head[4..8]),
            _ => synchsafe(&head[4..8]),
        };
        let format = head[9];
        // Covers and the like are passed over, as are compressed or encrypted frames.
        let packed = version == 3 && format & 0xc0 != 0 || version == 4 && format & 0x0c != 0;
        if !matches!(&head[..name], b"TXX" | b"TXXX") || size > 4096 || packed {
            skip(&mut body, size)?;
            continue;
        }
        let mut data = vec![0; size as usize];
        body.read_exact(&mut data).ok()?;
        if version == 4 && (format & 2 != 0 || flags & 0x80 != 0) {
            let mut joined = vec![];
            let mut frame = Resync {
                source: &data[..],
                after_ff: false,
            };
            frame.read_to_end(&mut joined).ok()?;
            data = joined;
        }
        if version == 4 && format & 1 != 0 {
            data.drain(..data.len().min(4));
        }
        let text = decode_text(&data);
        let mut parts = text.split('\0').map(|s| s.trim_start_matches('\u{feff}'));
        if parts.next().is_some_and(|k| k.eq_ignore_ascii_case(TAG)) {
            if let Some(db) = parts.next().and_then(parse_gain) {
                return Some(db);
            }
        }
    }
}
fn decode_text(data: &[u8]) -> String {
    let Some((&encoding, text)) = data.split_first() else {
        return String::new();
    };
    match encoding {
        0 => text.iter().map(|&b| b as char).collect(),
        1 | 2 => {
            let big = encoding == 2 || text.starts_with(&[0xfe, 0xff]);
            let units: Vec<u16> = text
                .chunks_exact(2)
                .map(|b| {
                    let b = [b[0], b[1]];
                    if big {
                        u16::from_be_bytes(b)
                    } else {
                        u16::from_le_bytes(b)
                    }
                })
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(text).into_owned(),
    }
}

// ---- Measuring

#[derive(Default)]
struct Meter {
    ebu: Option<EbuR128>,
    // Finished stretches and how often each is heard.
    parts: Vec<(EbuR128, u64)>,
    rate: u32,
    channels: u32,
    peak: u16,
    // The first 0.4 s, the shortest stretch BS.1770 can measure.
    head: Vec<i16>,
    longer: bool,
}
impl Meter {
    fn add(&mut self, pcm: &[i16], rate: u32, channels: u32) -> Option<()> {
        if self.ebu.is_none() || (rate, channels) != (self.rate, self.channels) {
            self.longer |= self.ebu.is_some();
            (self.rate, self.channels) = (rate, channels);
            let ebu = match &mut self.ebu {
                Some(e) => {
                    e.change_parameters(channels, rate).ok()?;
                    e
                }
                None => self.ebu.insert(EbuR128::new(channels, rate, Mode::I).ok()?),
            };
            // Mono is heard from both speakers.
            if channels == 1 {
                ebu.set_channel(0, Channel::DualMono).ok()?;
            }
        }
        self.peak = pcm.iter().fold(self.peak, |p, s| p.max(s.unsigned_abs()));
        self.ebu.as_mut()?.add_frames_i16(pcm).ok()?;
        if !self.longer {
            self.head.extend_from_slice(pcm);
            if self.head.len() as u64 >= rate as u64 * channels as u64 * 2 / 5 {
                self.longer = true;
                self.head = vec![];
            }
        }
        Some(())
    }
    /// Starts another stretch right after `before`, the last 0.4 s of the one before, so
    /// that the measuring windows across the cut are not lost.
    fn resume(&mut self, before: &[i16], rate: u32, channels: u32) -> Option<()> {
        let warm_up = before.len() / 4 / channels as usize * channels as usize;
        self.add(&[], rate, channels)?;
        let ebu = self.ebu.as_mut()?;
        ebu.seed_frames_i16(&before[..warm_up]).ok()?;
        ebu.add_frames_i16(&before[warm_up..]).ok()
    }
    /// Ends a stretch that is heard this many times.
    fn close(&mut self, times: u64) {
        self.parts.extend(self.ebu.take().map(|e| (e, times)));
    }
    fn finish(mut self) -> Option<Measured> {
        self.close(1);
        // A very short track is measured the way it is heard: looping.
        if !self.longer && !self.head.is_empty() && self.parts.len() == 1 {
            let ebu = &mut self.parts[0].0;
            let frames = self.head.len() / self.channels as usize;
            for _ in 0..(self.rate as usize).div_ceil(frames) {
                ebu.add_frames_i16(&self.head).ok()?;
            }
        }
        let heard = self
            .parts
            .iter()
            .flat_map(|(ebu, times)| (0..*times).map(move |_| ebu));
        let lufs = EbuR128::loudness_global_multiple(heard).ok();
        Some(Measured {
            // Silence gives minus infinity.
            lufs: lufs.map(|l| l as f32).filter(|l| (-70. ..=10.).contains(l)),
            peak: (self.peak as f32 / 32768.).min(1.),
        })
    }
}
/// Reads the track piece by piece until it ends or `live` turns false.
fn measure(path: &Path, live: &dyn Fn() -> bool) -> Option<Measured> {
    let mut meter = Meter::default();
    let mut pcm = Vec::with_capacity(4608);
    if path.extension()?.eq_ignore_ascii_case("ogg") {
        // The player's own stream, so that overlapping loop tails count towards the peak.
        let mut ogg = Vorbis::open_quietly(path)?;
        let (rate, channels) = (ogg.sample_rate(), ogg.channels() as u32);
        let stretches = ogg.stretches();
        let overlap = rate as usize * 2 / 5 * channels as usize;
        let mut before = vec![];
        for &(mut left, times) in stretches.iter().filter(|s| s.0 > 0) {
            if !before.is_empty() {
                meter.resume(&before, rate, channels)?;
            }
            while left > 0 {
                if !live() {
                    return None;
                }
                let n = left.min(4096 / channels as u64).max(1);
                left -= n;
                pcm.clear();
                pcm.extend(ogg.by_ref().take(n as usize * channels as usize));
                if pcm.len() < n as usize * channels as usize {
                    return None;
                }
                meter.add(&pcm, rate, channels)?;
                if stretches.len() > 1 {
                    before.extend_from_slice(&pcm);
                    before.drain(..before.len().saturating_sub(overlap));
                }
            }
            meter.close(times);
        }
        return meter.finish();
    }
    let mut track = Decoder::new(BufReader::new(File::open(path).ok()?)).ok()?;
    // Rate and channels belong to the frame whose first sample was just taken.
    while let Some(sample) = track.next() {
        if !live() {
            return None;
        }
        let (rate, channels) = (track.sample_rate(), track.channels() as usize);
        let n = track
            .current_frame_len()
            .filter(|&n| n > 0)
            .unwrap_or(4096 / channels * channels);
        pcm.clear();
        pcm.push(sample);
        pcm.extend(track.by_ref().take(n - 1));
        pcm.truncate(pcm.len() / channels * channels);
        meter.add(&pcm, rate, channels as u32)?;
    }
    meter.finish()
}

// ---- Background thread

pub fn lower_priority() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::*;
        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
    #[cfg(target_os = "macos")]
    crate::macos::lower_priority();
}

struct Worker {
    store: PathBuf,
    swept: Option<PathBuf>,
}
impl Worker {
    /// None if `live` turned false on the way.
    fn gain(&mut self, path: &Path, stamp: Stamp, live: &dyn Fn() -> bool) -> Option<f32> {
        let tag = tag_gain(path);
        if let Some(db) = tag.filter(|&db| db <= 0.) {
            return Some(factor(db, 0.));
        }
        // Raising by a tag still needs the peak.
        let Some(m) = self.measured(path, stamp, live) else {
            return live().then_some(1.);
        };
        let db = tag.or(m.lufs.map(|l| TARGET_LUFS - l)).unwrap_or(0.);
        Some(factor(db, m.peak))
    }
    fn measured(&mut self, path: &Path, stamp: Stamp, live: &dyn Fn() -> bool) -> Option<Measured> {
        let name = path.to_str();
        let found = load(&self.store)
            .into_iter()
            .find(|t| Some(t.path.as_str()) == name && t.stamp == stamp);
        if let Some(track) = found {
            return Some(track.measured);
        }
        // A damaged file can make the MP3 decoder panic.
        let run = std::panic::AssertUnwindSafe(|| measure(path, live));
        let measured = std::panic::catch_unwind(run).ok()??;
        if let Some(name) = name.filter(|_| Stamp::of(path) == stamp) {
            let folder = path.parent().map(Path::to_owned);
            let track = Track {
                path: name.into(),
                stamp,
                measured,
            };
            // Without the file the gain still works, it is just measured again next time.
            if save(&self.store, track, self.swept != folder).is_ok() {
                self.swept = folder;
            }
        }
        Some(measured)
    }
}

/// Finds gains on one low-priority thread, one track at a time. Dropping it ends the
/// thread, so nothing runs or waits while playback is stopped.
pub struct Leveler {
    jobs: Sender<(u64, PathBuf)>,
    done: Receiver<(PathBuf, Stamp, f32)>,
    latest: Arc<AtomicU64>,
    busy: Option<PathBuf>,
    known: HashMap<PathBuf, (Stamp, f32)>,
}
impl Leveler {
    pub fn new(store: PathBuf) -> Self {
        let (jobs, inbox) = channel::<(u64, PathBuf)>();
        let (outbox, done) = channel();
        let latest = Arc::new(AtomicU64::new(0));
        let current = latest.clone();
        // If this fails, `request` finds the channel closed and leaves the volume alone.
        let _ = std::thread::Builder::new()
            .name("loudness".into())
            .spawn(move || {
                lower_priority();
                let mut worker = Worker { store, swept: None };
                for (id, path) in inbox {
                    let live = || current.load(Ordering::Relaxed) == id;
                    let stamp = Stamp::of(&path);
                    if let Some(gain) = worker.gain(&path, stamp, &live) {
                        if outbox.send((path, stamp, gain)).is_err() {
                            return;
                        }
                    }
                }
            });
        Self {
            jobs,
            done,
            latest,
            busy: None,
            known: HashMap::new(),
        }
    }
    /// Starts on this track, giving up on any other one.
    pub fn request(&mut self, path: &Path) {
        if self.busy.as_deref() == Some(path) {
            return;
        }
        let id = self.latest.fetch_add(1, Ordering::Relaxed) + 1;
        self.busy = Some(path.to_owned());
        if self.jobs.send((id, path.to_owned())).is_err() {
            self.busy = None;
            self.known.insert(path.to_owned(), (Stamp::of(path), 1.));
        }
    }
    pub fn poll(&mut self) {
        while let Ok((path, stamp, gain)) = self.done.try_recv() {
            if self.busy.as_ref() == Some(&path) {
                self.busy = None;
            }
            self.known.insert(path, (stamp, gain));
        }
    }
    pub fn tried(&self, path: &Path) -> bool {
        self.known.contains_key(path)
    }
    pub fn gain(&self, path: &Path, stamp: Stamp) -> Option<f32> {
        self.known
            .get(path)
            .filter(|(s, _)| *s == stamp)
            .map(|(_, gain)| *gain)
    }
    /// Lets a file that was replaced since then be measured again.
    pub fn forget_if_changed(&mut self, path: &Path, stamp: Stamp) {
        if self.gain(path, stamp).is_none() {
            self.known.remove(path);
        }
    }
}
impl Drop for Leveler {
    fn drop(&mut self) {
        self.latest.store(u64::MAX, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::Sink;
    use std::time::{Duration, Instant};

    /// An empty folder of its own for each test.
    fn folder(name: &str) -> PathBuf {
        let dir = Path::new("target/test-loudness").join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    /// A mono 16-bit WAV with a 1 kHz tone.
    fn tone(path: &Path, db: f32, seconds: f32) {
        let frames = (seconds * 48000.) as u32;
        let mut wav =
            b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data"
                .to_vec();
        wav.extend((frames * 2).to_le_bytes());
        wav[4..8].copy_from_slice(&(36 + frames * 2).to_le_bytes());
        let top = 32767. * 10f32.powf(db / 20.);
        for i in 0..frames {
            let x = (i % 48) as f32 / 48. * std::f32::consts::TAU;
            wav.extend(((x.sin() * top).round() as i16).to_le_bytes());
        }
        fs::write(path, wav).unwrap();
    }
    fn worker(dir: &Path) -> Worker {
        Worker {
            store: dir.join("data/loudness.json"),
            swept: None,
        }
    }
    fn gain_of(worker: &mut Worker, path: &Path) -> f32 {
        worker.gain(path, Stamp::of(path), &|| true).unwrap()
    }
    fn db(factor: f32) -> f32 {
        20. * factor.log10()
    }
    /// What the player's sink puts out: loudness and peak in dB. That is one pass, or
    /// ten minutes if a loop tail makes the later passes sound different.
    fn heard(path: &Path, gain: f32) -> (f32, f32) {
        let frames = if path.extension().unwrap() == "ogg" {
            let ogg = Vorbis::open(path).unwrap();
            match ogg.stretches()[..] {
                [(once, _)] => once as usize,
                _ => 600 * ogg.sample_rate() as usize,
            }
        } else {
            let d = Decoder::new(BufReader::new(File::open(path).unwrap())).unwrap();
            let channels = d.channels() as usize;
            (d.count() / channels).max(48000)
        };
        let source = crate::open_source(path).unwrap();
        let (rate, channels) = (source.sample_rate(), source.channels() as u32);
        let (sink, output) = Sink::new_idle();
        sink.set_volume(gain);
        sink.append(source);
        let pcm: Vec<f32> = output.take(frames * channels as usize).collect();
        assert_eq!(pcm.len(), frames * channels as usize);
        let mut ebu = EbuR128::new(channels, rate, Mode::I).unwrap();
        if channels == 1 {
            ebu.set_channel(0, Channel::DualMono).unwrap();
        }
        ebu.add_frames_f32(&pcm).unwrap();
        let peak = pcm.iter().fold(0f32, |p, x| p.max(x.abs()));
        (ebu.loudness_global().unwrap() as f32, db(peak))
    }

    #[test]
    fn raising_stops_below_full_scale() {
        assert!((db(factor(-9., 1.)) + 9.).abs() < 0.001);
        assert!((db(factor(6., 0.1)) - 6.).abs() < 0.001);
        assert!((db(factor(6., 0.5)) - 5.0206).abs() < 0.001);
        // Already above the ceiling: neither raised nor lowered.
        assert_eq!(factor(6., 1.), 1.);
        assert_eq!(factor(0., 0.), 1.);
    }
    #[test]
    fn gain_tags() {
        for (text, expected) in [
            ("-7.89 dB", Some(-7.89)),
            ("+3.2 db", Some(3.2)),
            (" 1.5 ", Some(1.5)),
            ("0dB", Some(0.)),
            ("", None),
            ("dB", None),
            ("loud", None),
            ("-7,8 dB", None),
            ("NaN dB", None),
            ("inf", None),
            ("-300 dB", None),
            ("音量", None),
        ] {
            assert_eq!(parse_gain(text), expected, "{text}");
        }
        let tag = |version: u8, flags: u8, frames: &[u8]| {
            let n = frames.len();
            let mut t = b"ID3".to_vec();
            t.extend([version, 0, flags, 0, 0, (n >> 7) as u8, (n & 127) as u8]);
            t.extend(frames);
            t.extend(b"\xff\xfbaudio");
            id3_gain(&t[..])
        };
        let frame = |id: &[u8], text: &[u8]| {
            let mut f = id.to_vec();
            f.extend([0, 0, 0, text.len() as u8, 0, 0]);
            f.extend(text);
            f
        };
        let utf16 = |s: &str| -> Vec<u8> {
            std::iter::once(0xfeff)
                .chain(s.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect()
        };
        let latin = frame(b"TXXX", b"\0replaygain_track_gain\0-6.50 dB");
        assert_eq!(tag(3, 0, &latin), Some(-6.5));
        assert_eq!(tag(4, 0, &latin), Some(-6.5));
        let album = frame(b"TXXX", b"\x03REPLAYGAIN_ALBUM_GAIN\0-1 dB\0");
        let cover = frame(b"APIC", &[7; 100]);
        assert_eq!(
            tag(4, 0, &[album, cover, latin.clone()].concat()),
            Some(-6.5)
        );
        let mut text = vec![1];
        text.extend(utf16("REPLAYGAIN_TRACK_GAIN\0"));
        text.extend(utf16("+2.25 dB"));
        let wide = frame(b"TXXX", &text);
        assert_eq!(tag(3, 0, &wide), Some(2.25));
        // Unsynchronised: a zero follows each 0xFF.
        let spread = |b: &[u8]| -> Vec<u8> {
            b.iter()
                .flat_map(|&b| [b, 0].into_iter().take(1 + usize::from(b == 0xff)))
                .collect()
        };
        assert_eq!(tag(3, 0x80, &spread(&wide)), Some(2.25));
        assert_eq!(tag(4, 0x80, &frame(b"TXXX", &spread(&text))), Some(2.25));
        assert_eq!(
            tag(2, 0, b"TXX\0\0\x1e\0REPLAYGAIN_TRACK_GAIN\0-3.0 dB"),
            Some(-3.)
        );
        // A bad value, no tag, padding and a tag cut short.
        let bad = frame(b"TXXX", b"\0REPLAYGAIN_TRACK_GAIN\0+99 dB");
        assert_eq!(tag(3, 0, &bad), None);
        assert_eq!(tag(3, 0, &[0; 50]), None);
        assert_eq!(id3_gain(&b"\xff\xfb\x90\0nothing here"[..]), None);
        assert_eq!(
            id3_gain(&b"ID3\x03\0\0\0\0\x7f\x7fTXXX\0\0\0\x40"[..]),
            None
        );
    }
    #[test]
    fn different_levels_come_out_alike() {
        let dir = folder("levels");
        let mut w = worker(&dir);
        for level in [-3., -18., -30., -50.] {
            let path = dir.join(format!("tone{level}.wav"));
            tone(&path, level, 3.);
            let gain = gain_of(&mut w, &path);
            let (lufs, peak) = heard(&path, gain);
            assert!((lufs + 18.).abs() < 0.1, "{level}: {lufs}");
            assert!(peak < -1., "{level}: {peak}");
        }
        // Quiet with one loud click: raised only until the click reaches -1 dBFS.
        let path = dir.join("click.wav");
        tone(&path, -40., 3.);
        let mut wav = fs::read(&path).unwrap();
        wav[90000..90002].copy_from_slice(&16384i16.to_le_bytes());
        fs::write(&path, wav).unwrap();
        let gain = gain_of(&mut w, &path);
        let (lufs, peak) = heard(&path, gain);
        assert!((peak + 1.).abs() < 0.01 && lufs < -30., "{lufs} {peak}");
    }
    /// Both files get much louder or softer after the first pass. `short` has a loop of
    /// 0.6 s under a tail of 3 s, `long` a loop of 11 s, a soft intro and a loud tail.
    #[test]
    fn loop_tails_count_as_heard() {
        let dir = folder("tails");
        let mut w = worker(&dir);
        for (name, bytes, laps) in [
            (
                "short.ogg",
                &include_bytes!("testdata/looptail-short.ogg")[..],
                2,
            ),
            ("long.ogg", include_bytes!("testdata/looptail-long.ogg"), 4),
        ] {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            assert_eq!(Vorbis::open(&path).unwrap().stretches().len(), laps);
            let gain = gain_of(&mut w, &path);
            let (lufs, peak) = heard(&path, gain);
            println!(
                "{name}: {:+.2} dB -> {lufs:.2} LUFS, peak {peak:.2}",
                db(gain)
            );
            assert!((lufs + 18.).abs() < 0.1, "{name}: {lufs}");
            assert!(peak < -1., "{name}: {peak}");
        }
    }
    #[test]
    fn silent_short_and_broken_files() {
        let dir = folder("odd");
        let mut w = worker(&dir);
        let path = dir.join("silent.wav");
        tone(&path, -200., 2.);
        assert_eq!(gain_of(&mut w, &path), 1.);
        // Shorter than BS.1770 can measure, so it counts as heard: looping.
        for seconds in [0.01, 0.1, 0.399, 0.4] {
            let path = dir.join(format!("short{seconds}.wav"));
            tone(&path, -6., seconds);
            let gain = db(gain_of(&mut w, &path));
            assert!((gain + 12.).abs() < 0.2, "{seconds}: {gain}");
        }
        for (name, bytes) in [
            ("empty.wav", &b""[..]),
            ("text.mp3", b"not music"),
            ("text.ogg", b"OggS not music"),
            ("header.wav", b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0"),
        ] {
            fs::write(dir.join(name), bytes).unwrap();
            assert_eq!(gain_of(&mut w, &dir.join(name)), 1., "{name}");
        }
        assert_eq!(gain_of(&mut w, &dir.join("missing.wav")), 1.);
        // Only what could be measured is on file, silence included.
        assert_eq!(load(&w.store).len(), 5);
    }
    #[test]
    fn store_is_reused_until_the_file_changes() {
        let dir = folder("store");
        let path = dir.join("曲.wav");
        tone(&path, -10., 1.);
        let mut w = worker(&dir);
        let first = gain_of(&mut w, &path);
        assert!((db(first) + 8.).abs() < 0.1);
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&w.store).unwrap()).unwrap();
        assert_eq!(json["version"], VERSION);
        let row = json["tracks"][0].as_object().unwrap();
        let mut keys: Vec<_> = row.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["lufs", "modified", "path", "peak", "size"]);
        // A new worker, as after a restart, takes the stored value: prove it by changing it.
        let stamp = Stamp::of(&path);
        let mut tracks = load(&w.store);
        tracks[0].measured.lufs = Some(-20.);
        tracks[0].measured.peak = 0.1;
        save(&w.store, tracks.remove(0), false).unwrap();
        assert!((db(gain_of(&mut worker(&dir), &path)) - 2.).abs() < 0.001);
        // Same size, new time.
        tone(&path, -14., 1.);
        let later = std::time::SystemTime::now() + Duration::from_secs(5);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_ne!(Stamp::of(&path), stamp);
        assert!((db(gain_of(&mut worker(&dir), &path)) + 4.).abs() < 0.1);
        // Same time, new size.
        tone(&path, -8., 1.5);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!((db(gain_of(&mut worker(&dir), &path)) + 10.).abs() < 0.1);
        assert_eq!(load(&w.store).len(), 1);
    }
    #[test]
    fn damaged_store_is_measured_again() {
        let dir = folder("damaged");
        let path = dir.join("a.wav");
        tone(&path, -10., 1.);
        let store = worker(&dir).store;
        gain_of(&mut worker(&dir), &path);
        let good = fs::read(&store).unwrap();
        let text = String::from_utf8(good.clone()).unwrap();
        let odd = text.replace("\"peak\":", "\"peak\":9");
        let version = |n: u32| {
            let changed = text.replace(
                &format!("\"version\":{VERSION}"),
                &format!("\"version\":{n}"),
            );
            assert_ne!(changed, text);
            changed.replace("\"lufs\":-", "\"lufs\":-3")
        };
        // Values from before measuring changed, and from a later version.
        let (older, newer) = (version(1), version(VERSION + 1));
        for bytes in [
            &good[..good.len() / 2],
            b"",
            b"\0\xff\xfe",
            b"{}",
            odd.as_bytes(),
            older.as_bytes(),
            newer.as_bytes(),
        ] {
            fs::write(&store, bytes).unwrap();
            assert!(load(&store).is_empty());
            assert!((db(gain_of(&mut worker(&dir), &path)) + 8.).abs() < 0.1);
            assert_eq!(fs::read(&store).unwrap(), good);
        }
        fs::remove_file(&store).unwrap();
        gain_of(&mut worker(&dir), &path);
        assert_eq!(fs::read(&store).unwrap(), good);
        // Not writable at all: the gain is still found, and no temporary file stays behind.
        fs::remove_file(&store).unwrap();
        fs::create_dir(&store).unwrap();
        assert!((db(gain_of(&mut worker(&dir), &path)) + 8.).abs() < 0.1);
        assert_eq!(fs::read_dir(store.parent().unwrap()).unwrap().count(), 1);
    }
    #[test]
    fn store_does_not_grow_forever() {
        let dir = folder("limit");
        let store = dir.join("loudness.json");
        let row = |path: &Path| Track {
            path: path.to_str().unwrap().into(),
            stamp: Stamp::default(),
            measured: Measured {
                lufs: Some(-10.),
                peak: 0.5,
            },
        };
        let here = |name: &str| dir.join(name);
        fs::write(here("a.wav"), "").unwrap();
        fs::write(here("b.wav"), "").unwrap();
        let unplugged = Path::new("target/test-loudness/unplugged/c.wav");
        for path in [&here("deleted.wav"), unplugged, &here("a.wav")] {
            save(&store, row(path), false).unwrap();
        }
        let names = || -> Vec<String> {
            let name = |t: &Track| Path::new(&t.path).file_name().unwrap().to_owned();
            load(&store)
                .iter()
                .map(|t| name(t).into_string().unwrap())
                .collect()
        };
        assert_eq!(names(), ["deleted.wav", "c.wav", "a.wav"]);
        // If the new track is gone as well, its disk is: nothing is dropped.
        save(&store, row(&here("pulled.wav")), true).unwrap();
        assert_eq!(names().len(), 4);
        // Otherwise deleted files of this folder go, and other folders are left alone.
        save(&store, row(&here("b.wav")), true).unwrap();
        assert_eq!(names(), ["c.wav", "a.wav", "b.wav"]);
        let tracks = (0..MAX_TRACKS)
            .map(|i| row(Path::new(&format!("elsewhere/{i}.wav"))))
            .collect();
        let full = Store {
            version: VERSION,
            tracks,
        };
        fs::write(&store, serde_json::to_vec(&full).unwrap()).unwrap();
        save(&store, row(&here("a.wav")), true).unwrap();
        let names = names();
        assert_eq!(names.len(), MAX_TRACKS);
        assert_eq!((&*names[0], &*names[MAX_TRACKS - 1]), ("1.wav", "a.wav"));
        println!(
            "{MAX_TRACKS} rows: {} bytes",
            fs::metadata(&store).unwrap().len()
        );
    }
    #[test]
    fn newest_request_wins() {
        let dir = folder("requests");
        let (long, short) = (dir.join("long.wav"), dir.join("short.wav"));
        tone(&long, -10., 120.);
        tone(&short, -28., 1.);
        let mut l = Leveler::new(dir.join("loudness.json"));
        l.request(&long);
        std::thread::sleep(Duration::from_millis(5));
        l.request(&short);
        let start = Instant::now();
        while !l.tried(&short) {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(1));
            l.poll();
        }
        assert!(!l.tried(&long));
        let stamp = Stamp::of(&short);
        assert!((db(l.gain(&short, stamp).unwrap()) - 10.).abs() < 0.1);
        // Another file under the same name does not get the old gain.
        assert_eq!(l.gain(&short, Stamp::default()), None);
        l.forget_if_changed(&short, Stamp::default());
        assert!(!l.tried(&short));
        l.request(&long);
        let latest = Arc::downgrade(&l.latest);
        drop(l);
        // The thread gives up and lets go of everything.
        while latest.strong_count() > 0 {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(load(&dir.join("loudness.json")).len(), 1);
    }
    /// Files named `*tag-7.5.*` carry that gain; the others must come out at -18 LUFS,
    /// or at a peak of -1 dBFS if they cannot be raised that far.
    #[test]
    #[ignore = "LOUDNESS_TEST_DIR points to local MP3, WAV and OGG files"]
    fn real_formats() {
        let source = PathBuf::from(std::env::var_os("LOUDNESS_TEST_DIR").unwrap());
        let mut w = worker(&folder("formats"));
        let mut files = crate::scan(&source);
        files.sort();
        assert!(!files.is_empty());
        // Ten minutes of decoding per loop: one thread each.
        std::thread::scope(|scope| {
            let gains: Vec<_> = files
                .iter()
                .map(|path| {
                    let before = (Stamp::of(path), fs::read(path).unwrap());
                    let start = Instant::now();
                    let gain = gain_of(&mut w, path);
                    let time = start.elapsed();
                    assert!(before == (Stamp::of(path), fs::read(path).unwrap()));
                    (path, gain, time)
                })
                .collect();
            for (path, gain, time) in gains {
                scope.spawn(move || {
                    let (lufs, peak) = heard(path, gain);
                    let (was, top) = heard(path, 1.);
                    let name = path.file_stem().unwrap().to_str().unwrap();
                    println!(
                        "{:26} {was:7.2} LUFS, peak {top:6.2} -> {:+6.2} dB -> {lufs:7.2} LUFS, peak {peak:6.2}  ({time:.0?})",
                        path.file_name().unwrap().to_str().unwrap(),
                        db(gain)
                    );
                    assert!(gain <= 1. || peak < -0.98, "{name}: {peak}");
                    if let Some((_, tag)) = name.split_once("tag") {
                        assert!((db(gain) - tag.parse::<f32>().unwrap()).abs() < 0.01);
                    } else if gain == 1. {
                        // No room to raise it at all.
                        assert!(top > -1., "{name}: {top}");
                    } else if gain > 1. && peak > -1.1 {
                        assert!(lufs < -18., "{name}: {lufs}");
                    } else {
                        assert!((lufs + 18.).abs() < 0.2, "{name}: {lufs}");
                    }
                });
            }
        });
    }
}
